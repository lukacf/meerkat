//! The committed view itself: where a session has one, where it has none,
//! which of its two forms it has (the status alone while the session's body
//! is on the host, every answer once the body is in memory), what a session
//! without one answers, and what a view costs.
//!
//! The rows of the parent module say what a reader is told; they name no
//! view. These name it: every path that changes what the adapter's memory
//! or the host holds for a session either takes the view out or publishes
//! it again under the session's scope, so a reader never finds a stale one.

use super::*;

// A session without a view, while its save is with the host. The view is
// taken out after the save's batch reached the host. Every read of the list
// then waits for the batch, as it did before there was a view, and answers
// what the save committed once it landed: the answers a restart reads from
// the host. The adopted batch published the view again.
#[tokio::test(start_paused = true)]
async fn a_session_without_a_committed_view_is_read_under_its_lock_as_before() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;
    assert!(store.has_committed_session_for_test(&runtime_id));

    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    store.drop_committed_session_for_test(&runtime_id);
    let during = committed_reads(&store, &runtime_id).await;
    assert!(!save.is_finished(), "the host still holds the save's batch");
    assert_eq!(
        waited(&during),
        COMMITTED_READS.to_vec(),
        "without a view every read waits for the save, as before"
    );

    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
    assert!(
        store.has_committed_session_for_test(&runtime_id),
        "the adopted batch published the view again"
    );
    let after = committed_reads(&store, &runtime_id).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert!(
        differing(&after, &before).contains(&"load_whole_blob_store_authority"),
        "the reads answer what the save committed"
    );

    drop(store);
    drop(realm);
    host.expire_lease();
    let (_realm, restarted) = open_shared(&host).await;
    assert_eq!(
        differing(&committed_reads(&restarted, &runtime_id).await, &after),
        Vec::<&str>::new(),
        "the host does not hold what these reads answered"
    );
}

// A session without a view, with no save in flight: the next call that
// names it publishes one, under the scope it takes anyway. A read does, and
// a save does before it changes memory, so the readers of that very save
// are told the state before it.
#[tokio::test(start_paused = true)]
async fn a_session_without_a_committed_view_gets_one_at_its_next_call() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    let before = committed_reads(&store, &runtime_id).await;

    store.drop_committed_session_for_test(&runtime_id);
    assert!(!store.has_committed_session_for_test(&runtime_id));
    store
        .load_input_states(&runtime_id)
        .await
        .expect("a read outside the list");
    assert!(
        store.has_committed_session_for_test(&runtime_id),
        "a call that names the session publishes its view"
    );
    assert_eq!(
        differing(&committed_reads(&store, &runtime_id).await, &before),
        Vec::<&str>::new()
    );

    store.drop_committed_session_for_test(&runtime_id);
    let gate = hold_commits(&host);
    session.push(Message::User(UserMessage::text("the next turn")));
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    let during = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "the save published the view before it changed memory"
    );
    assert_eq!(differing(&during, &before), Vec::<&str>::new());
    release_commits(&host, &gate);
    save.await.unwrap().expect("the document commit lands");
}

// A refused batch takes the view out: memory may hold what the host does
// not, so no reader is told the session's state without its lock, and the
// lock answers the scope's refusal.
#[tokio::test(start_paused = true)]
async fn a_refused_batch_takes_the_committed_view_out() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;
    assert!(store.has_committed_session_for_test(&runtime_id));

    host.faults.lock().unwrap().conflict = 1;
    session.push(Message::User(UserMessage::text("the next turn")));
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect_err("the host refused the save's batch");
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "a poisoned scope has no view"
    );
    store
        .load_input_states(&runtime_id)
        .await
        .expect_err("the scope refuses");
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "a refused call publishes none"
    );
}

// A poison an adapter reports takes the view out too, whatever reported it.
// Every read of the list then answers the scope's refusal, at once, and
// none of them builds a view.
#[tokio::test(start_paused = true)]
async fn a_poison_takes_the_committed_view_out() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    assert!(store.has_committed_session_for_test(&runtime_id));

    let id = ScopeId::new(crate::store::spi::RUNTIME_FAMILY, runtime_id.0.clone());
    {
        let cell = realm.cell(&id);
        let mut state = cell.lock().await;
        realm.poison(&mut state, "a row's poison");
    }
    assert!(!store.has_committed_session_for_test(&runtime_id));
    let after = committed_reads(&store, &runtime_id).await;
    assert!(
        after
            .values()
            .all(|answer| answer.starts_with("refused: ScopeRefused")),
        "every read answers the scope's refusal: {after:?}"
    );
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "a read of a scope that refuses its calls builds no view"
    );
}

// A session whose scope refuses its calls, while a call has that scope. The
// scope has no view and gets none, so no view answers its reads. A read of
// the list that finds the scope free takes it and answers its refusal. One
// that finds it taken answers the same refusal, from the realm's record of
// the scope, and does not wait for the call that has it: here the row has
// the scope and never lets it go while the reads are made.
#[tokio::test(start_paused = true)]
async fn a_read_of_a_session_whose_scope_refuses_answers_the_refusal_while_a_call_has_the_scope() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let cell = realm.cell(&ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        runtime_id.0.clone(),
    ));
    {
        let mut state = cell.lock().await;
        realm.poison(&mut state, "a row's poison");
    }
    let with_the_scope_free = committed_reads(&store, &runtime_id).await;
    assert!(
        with_the_scope_free
            .values()
            .all(|answer| answer.starts_with("refused: ScopeRefused")),
        "every read answers the scope's refusal: {with_the_scope_free:?}"
    );

    let taken = cell.lock().await;
    let with_the_scope_taken = committed_reads(&store, &runtime_id).await;
    assert_eq!(
        waited(&with_the_scope_taken),
        Vec::<&str>::new(),
        "these reads waited for the call that has the scope"
    );
    assert_eq!(
        differing(&with_the_scope_taken, &with_the_scope_free),
        Vec::<&str>::new(),
        "the refusal is the one the scope answers under its lock"
    );
    drop(taken);
    assert!(!store.has_committed_session_for_test(&runtime_id));
}

// The two forms of a view. After a restart the session's body is on the
// host and the session has no view: the open builds none. Its first status
// read builds one of its status alone, which memory holds without the body,
// and answers from it: the read is recorded once, as answered by the view,
// and no call that takes the store's gate is recorded beside it. The first
// read of the document loads the body, and the full view takes the place of
// the other. An archive lets the body go again, and the view is of the
// status alone once more.
#[tokio::test(start_paused = true)]
async fn a_view_holds_the_status_alone_while_the_body_is_on_the_host_and_every_answer_once_it_is_in_memory()
 {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&opened.1).await;

    let (_realm, store) = reopen(&host, opened).await;
    assert!(!store.runtime_loaded_for_test(&runtime_id.0).await);
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "the open builds no view"
    );
    store.record_calls_for_test();
    store
        .load_runtime_session_catalog_entry(&runtime_id)
        .await
        .expect("a status read");
    assert_eq!(
        store.recorded_calls_for_test(),
        vec![("load_runtime_session_catalog_entry", true)],
        "the read built the view and answered from it, and took no share of the gate"
    );
    assert!(
        store.has_committed_session_for_test(&runtime_id)
            && !store.has_committed_body_for_test(&runtime_id),
        "the first status read published the session's status, and nothing of its body"
    );
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "a status read loads no body"
    );
    store
        .load_whole_blob_store_authority(&runtime_id)
        .await
        .expect("a read of the document");
    assert!(store.runtime_loaded_for_test(&runtime_id.0).await);
    assert!(
        store.has_committed_body_for_test(&runtime_id),
        "the body load put the full view in its place"
    );

    session
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the archive");
    assert!(!store.runtime_loaded_for_test(&runtime_id.0).await);
    assert!(
        store.has_committed_session_for_test(&runtime_id)
            && !store.has_committed_body_for_test(&runtime_id),
        "the body left memory, and the view is of the status alone"
    );
}

// A view of the status alone answers what memory answers under the
// session's lock. The session is at rest and no call has named it since the
// open, so it has no view; its first status read builds one. The status
// reads are asked of the store, and the in-memory store is asked the same
// three while the session's scope is held as a reading call holds it. The
// body stays on the host throughout.
#[tokio::test(start_paused = true)]
async fn a_view_of_the_status_alone_answers_what_the_status_reads_answer_under_the_sessions_lock() {
    for left in [Left::AsSaved, Left::BeforeTheOpsFold] {
        let at_rest = AtRest::open(left).await;
        let (store, runtime_id) = (&at_rest.store, &at_rest.runtime_id);
        assert!(
            !store.has_committed_session_for_test(runtime_id),
            "no call has named the session since the open"
        );
        store.record_calls_for_test();
        let of_the_view = reads_of(store, runtime_id, &STATUS_READS).await;
        assert!(
            store
                .recorded_calls_for_test()
                .iter()
                .all(|(_, from_the_view)| *from_the_view),
            "the view answered the status reads"
        );
        assert!(
            store.has_committed_session_for_test(runtime_id)
                && !store.has_committed_body_for_test(runtime_id),
            "the first of them built a view of the status alone"
        );

        let held = store
            .locked_for_test(&[ScopeId::new(
                crate::store::spi::RUNTIME_FAMILY,
                runtime_id.0.clone(),
            )])
            .await
            .expect("the session's scope");
        let memory = store.memory_for_test();
        let under_the_lock = BTreeMap::from([
            (
                "load_machine_lifecycle_record",
                text_of(
                    <crate::store::InMemoryRuntimeStore as RuntimeStore>::load_machine_lifecycle_record(
                        memory, runtime_id,
                    )
                    .await,
                ),
            ),
            (
                "load_runtime_session_catalog_entry",
                text_of(
                    <crate::store::InMemoryRuntimeStore as crate::store::RuntimeSessionAuthorityOps>::load_runtime_session_catalog_entry(
                        memory, runtime_id,
                    )
                    .await,
                ),
            ),
            (
                "observe_machine_lifecycle",
                text_of(
                    <crate::store::InMemoryRuntimeStore as RuntimeStore>::observe_machine_lifecycle(
                        memory, runtime_id,
                    )
                    .await,
                ),
            ),
        ]);
        drop(held);
        assert_eq!(of_the_view, under_the_lock);
        assert_eq!(
            differing(&of_the_view, &at_rest.committed),
            Vec::<&str>::new()
        );
        assert!(
            !store.runtime_loaded_for_test(&runtime_id.0).await,
            "no status read loaded the body"
        );
    }
}

// A status read that fails in memory. Nothing a host does makes one of the
// three fail: they are lookups in what memory holds. The in-memory store's
// test hook makes one fail here. A view is built from what memory answers
// under the session's lock, the failure included, so a reader is told the
// failure at once, during the session's held save too, and not the answer
// of the view built before it. The next adopted batch publishes memory's
// answers again.
#[tokio::test(start_paused = true)]
async fn a_status_read_that_fails_in_memory_answers_its_failure_at_once() {
    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let before = reads_of(&at_rest.store, &at_rest.runtime_id, &STATUS_READS).await;
    assert_eq!(differing(&before, &at_rest.committed), Vec::<&str>::new());

    // The first save after the restart loads the body and publishes the
    // full view: that publish meets the failure.
    at_rest
        .store
        .memory_for_test()
        .fail_next_machine_lifecycle_observation();
    let commit = at_rest.document_commit();
    let mut held = at_rest.start(commit).await;
    at_rest
        .status_answers_the_committed_state("while the host held the read of its body")
        .await;
    at_rest.until_the_host_holds_the_batch(&mut held).await;
    let during = reads_of(&at_rest.store, &at_rest.runtime_id, &STATUS_READS).await;
    assert!(
        !held.call.is_finished(),
        "the host still holds the save's batch"
    );
    assert_eq!(
        waited(&during),
        Vec::<&str>::new(),
        "these status reads waited for the save"
    );
    assert!(
        during["observe_machine_lifecycle"].starts_with("refused: ReadFailed"),
        "the read that failed in memory answers its failure: {during:?}"
    );
    assert_eq!(
        differing(&during, &at_rest.committed),
        vec!["observe_machine_lifecycle"],
        "the other two answer the committed state"
    );

    at_rest.land(held).await;
    let after = reads_of(&at_rest.store, &at_rest.runtime_id, &STATUS_READS).await;
    assert_eq!(waited(&after), Vec::<&str>::new());
    assert_eq!(
        after["observe_machine_lifecycle"], before["observe_machine_lifecycle"],
        "the adopted batch published memory's answer again"
    );
}

// A failure of one of memory's reads is the answer of the read that met it,
// and is not kept. The session is at rest and has no view. The hook fails
// the next observation: the first read of it builds the session's view, is
// told the failure memory answered, and answers it at once. The view holds
// that failure beside the two answers that did not fail, which a read is
// still told from it. The session's scope is free, so the next read of the
// observation asks memory again, and answers what memory answers now: no
// save had to land in between.
#[tokio::test(start_paused = true)]
async fn a_failure_of_a_status_read_in_memory_is_not_kept_past_the_read_that_met_it() {
    let at_rest = AtRest::open(Left::AsSaved).await;
    let (store, runtime_id) = (&at_rest.store, &at_rest.runtime_id);
    store
        .memory_for_test()
        .fail_next_machine_lifecycle_observation();
    let met = reads_of(store, runtime_id, &["observe_machine_lifecycle"]).await;
    assert!(
        met["observe_machine_lifecycle"].starts_with("refused: ReadFailed"),
        "the read that met the failure answers it: {met:?}"
    );
    assert!(
        store.has_committed_session_for_test(runtime_id),
        "the read built the session's view"
    );

    store.record_calls_for_test();
    let beside = reads_of(
        store,
        runtime_id,
        &[
            "load_machine_lifecycle_record",
            "load_runtime_session_catalog_entry",
        ],
    )
    .await;
    assert_eq!(
        differing(&beside, &at_rest.committed),
        Vec::<&str>::new(),
        "the two answers that did not fail are the committed state"
    );
    assert!(
        store
            .recorded_calls_for_test()
            .iter()
            .all(|(_, from_the_view)| *from_the_view),
        "the view answered them"
    );

    let again = reads_of(store, runtime_id, &STATUS_READS).await;
    assert_eq!(waited(&again), Vec::<&str>::new());
    assert_eq!(
        differing(&again, &at_rest.committed),
        Vec::<&str>::new(),
        "the next read of the observation asked memory again"
    );
    assert!(
        !store.runtime_loaded_for_test(&runtime_id.0).await,
        "none of these reads loaded the body"
    );
}

// Nothing is built for a session that nothing asks about. After a restart
// no session has a view. A session's first status read builds that
// session's view by taking its scope when it is free: the read is answered
// by the view it built, no call is recorded as taking the store's gate, the
// host is asked nothing, no body is loaded, nothing stays queued for the
// scope or for the gate, and the session beside it still has no view.
#[tokio::test(start_paused = true)]
async fn a_sessions_first_status_read_builds_the_view_of_that_session_alone() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let (_session, asked, _base) = committed_session(&opened.1).await;
    let (_session, beside, _base) = committed_session(&opened.1).await;
    let committed = committed_reads(&opened.1, &asked).await;
    let (realm, store) = reopen(&host, opened).await;
    for runtime_id in [&asked, &beside] {
        assert!(
            !store.has_committed_session_for_test(runtime_id),
            "the open builds no view"
        );
    }
    let asked_of_the_host = host.read_count();

    store.record_calls_for_test();
    let status = reads_of(&store, &asked, &STATUS_READS).await;
    assert_eq!(
        store.recorded_calls_for_test(),
        STATUS_READS.map(|name| (name, true)).to_vec(),
        "each status read was answered by the view, and none took a share of the gate"
    );
    assert_eq!(waited(&status), Vec::<&str>::new());
    assert_eq!(differing(&status, &committed), Vec::<&str>::new());
    assert!(
        store.has_committed_session_for_test(&asked) && !store.has_committed_body_for_test(&asked),
        "the session that was asked about has a view of its status alone"
    );
    assert!(
        !store.has_committed_session_for_test(&beside),
        "nothing was built for the session beside it"
    );
    assert_eq!(
        host.read_count(),
        asked_of_the_host,
        "the status reads asked the host nothing"
    );
    assert!(!store.runtime_loaded_for_test(&asked.0).await);
    let scope = crate::store::spi::handoff::LockKey::Scope(ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        asked.0.clone(),
    ));
    assert_eq!(
        realm.handoff().queued_for(&scope),
        0,
        "no call is counted as queued for the session"
    );
    assert_eq!(
        store.queued_for_the_gate_for_test(),
        0,
        "no call is counted as queued for the gate"
    );
}

// The two publishes of a save of a session at rest. While the host holds
// the read of the body, the session has a view of its status alone; once
// the body is in memory and the host holds the batch, the full view stands
// in its place, and it stands again once the batch landed. A document
// commit and the save of the documents whole alike.
#[tokio::test(start_paused = true)]
async fn a_save_of_a_session_at_rest_publishes_its_status_before_the_load_and_the_full_view_before_the_batch()
 {
    async fn the_two_publishes<T: std::fmt::Debug>(at_rest: &AtRest, mut held: HeldAtRest<T>) {
        let (store, runtime_id) = (&at_rest.store, &at_rest.runtime_id);
        assert!(
            store.has_committed_session_for_test(runtime_id)
                && !store.has_committed_body_for_test(runtime_id),
            "while the body loads the view is of the status alone"
        );
        at_rest.until_the_host_holds_the_batch(&mut held).await;
        assert!(
            store.has_committed_body_for_test(runtime_id),
            "the full view stands before the batch is sent"
        );
        at_rest.land(held).await;
        assert!(
            store.has_committed_body_for_test(runtime_id),
            "the adopted batch published the full view again"
        );
    }

    let mut at_rest = AtRest::open(Left::AsSaved).await;
    let commit = at_rest.document_commit();
    let held = at_rest.start(commit).await;
    the_two_publishes(&at_rest, held).await;

    let at_rest = AtRest::open(Left::Segmented).await;
    let held = at_rest.start(at_rest.whole_document_save()).await;
    the_two_publishes(&at_rest, held).await;
}

// An archive the host held. During the hold the session has its full view,
// which answers the session before the archive; once the archive landed the
// body has left memory and the view is of the status alone.
#[tokio::test(start_paused = true)]
async fn an_archive_the_host_held_leaves_the_session_with_a_view_of_its_status_alone() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (mut session, runtime_id, _base) = committed_session(&store).await;

    let gate = hold_commits(&host);
    session
        .set_lifecycle_terminal(SessionLifecycleTerminal::Archived)
        .expect("the terminal is set");
    let save = start_document_commit(&host, &store, &runtime_id, &session).await;
    assert!(
        store.has_committed_body_for_test(&runtime_id),
        "during the hold the session has its full view"
    );
    release_commits(&host, &gate);
    save.await.unwrap().expect("the archive lands");
    assert!(!store.runtime_loaded_for_test(&runtime_id.0).await);
    assert!(
        store.has_committed_session_for_test(&runtime_id)
            && !store.has_committed_body_for_test(&runtime_id),
        "the body left memory, and the view is of the status alone"
    );
}

// The realm's half, on a scope of the rows' own family: a view an adapter
// published is taken out by every adopted batch, by the batch that deletes
// the scope and by a poison, and none is published for a scope that refuses
// its calls.
#[tokio::test]
async fn the_realm_takes_a_published_view_out_at_an_adopted_batch_at_a_delete_and_at_a_poison() {
    let host = Arc::new(TestHost::new());
    let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
        .await
        .unwrap();
    let id = ScopeId::new(TEST_FAMILY, "viewed");
    let set = |value: Option<&'static [u8]>| {
        ScopeDelta::Changes(vec![(
            "pin".into(),
            value.map(|bytes| Arc::new(bytes.to_vec())),
        )])
    };
    let publish = || async {
        let cell = realm.cell(&id);
        let state = cell.lock().await;
        realm.publish_committed_view(&state, Arc::new("a view"));
    };

    commit_one(&realm, &id, set(Some(b"one"))).await.unwrap();
    assert!(realm.committed_view(&id).is_none(), "nothing was published");
    publish().await;
    assert!(realm.committed_view(&id).is_some());

    commit_one(&realm, &id, set(Some(b"two"))).await.unwrap();
    assert!(
        realm.committed_view(&id).is_none(),
        "an adopted batch takes the view out"
    );
    publish().await;
    commit_one(&realm, &id, set(None)).await.unwrap();
    assert!(
        realm.committed_view(&id).is_none(),
        "the batch that deletes the scope takes the view out"
    );

    commit_one(&realm, &id, set(Some(b"three"))).await.unwrap();
    publish().await;
    assert!(realm.committed_view(&id).is_some());
    {
        let cell = realm.cell(&id);
        let mut state = cell.lock().await;
        realm.poison(&mut state, "a row's poison");
    }
    assert!(
        realm.committed_view(&id).is_none(),
        "a poison takes the view out"
    );
    publish().await;
    assert!(
        realm.committed_view(&id).is_none(),
        "a scope that refuses its calls gets no view"
    );
}

// A realm that lost its fence refuses every call, and a read of the list
// with it: the view is not asked. The loss takes the view of every session
// out, and nothing is published after it: a publish under a scope the row
// takes then leaves no view.
#[tokio::test(start_paused = true)]
async fn a_realm_that_lost_its_fence_answers_no_read_from_a_committed_view() {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let (_other_session, other, _base) = committed_session(&store).await;
    assert!(store.has_committed_session_for_test(&runtime_id));
    assert!(store.has_committed_session_for_test(&other));

    let _ = realm.poison_all("a row's loss of the fence".to_string());
    assert!(
        !store.has_committed_session_for_test(&runtime_id)
            && !store.has_committed_session_for_test(&other),
        "the loss of the realm takes every view out"
    );
    let after = committed_reads(&store, &runtime_id).await;
    assert!(
        after
            .values()
            .all(|answer| answer.starts_with("refused: RealmRefused")),
        "every read answers the realm's refusal: {after:?}"
    );

    {
        let cell = realm.cell(&ScopeId::new(
            crate::store::spi::RUNTIME_FAMILY,
            runtime_id.0.clone(),
        ));
        let state = cell.lock().await;
        store.publish_committed_session_for_test(&state).await;
    }
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "nothing is published once the realm is lost"
    );
}

/// The reads of the list, begun while the row has the scope of a session
/// that has no view, so that each waits for the row; then `refuse` runs
/// under the row's hold. Answers what the reads answered while the row still
/// had the scope, and what the same reads answer once the row let it go. A
/// read that still waits once `refuse` has run fails the row, and so does
/// one that took time to answer.
async fn told_to_the_reads_that_wait_when(
    refuse: impl FnOnce(&SpiRealm, &mut crate::store::spi::ScopeState),
) -> (
    BTreeMap<&'static str, String>,
    BTreeMap<&'static str, String>,
) {
    let host = Arc::new(TestHost::new());
    let (realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let cell = realm.cell(&ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        runtime_id.0.clone(),
    ));
    let mut taken = cell.lock().await;
    store.drop_committed_session_for_test(&runtime_id);
    let waiting: Vec<(&'static str, tokio::task::JoinHandle<String>)> = COMMITTED_READS
        .iter()
        .map(|&name| (name, start_read(&store, &runtime_id, name)))
        .collect();
    tokio::time::sleep(AT_ONCE).await;
    for (name, read) in &waiting {
        assert!(
            !read.is_finished(),
            "{name} answered while the session had no view and the row had its scope"
        );
    }

    refuse(&realm, &mut taken);
    let refused = tokio::time::Instant::now();
    let mut told = BTreeMap::new();
    for (name, read) in waiting {
        let answer = tokio::time::timeout(AT_ONCE, read)
            .await
            .unwrap_or_else(|_| panic!("{name} still waited for the scope once it refused"))
            .expect("the read's task");
        told.insert(name, answer);
    }
    assert_eq!(
        tokio::time::Instant::now(),
        refused,
        "a read took time once the refusal had begun"
    );
    assert!(
        !store.has_committed_session_for_test(&runtime_id),
        "a read of a scope that refuses builds no view"
    );
    drop(taken);
    (told, committed_reads(&store, &runtime_id).await)
}

// A read that is waiting when its session's scope starts to refuse. The row
// has the scope and the session has no view, so every read of the list waits
// for the row. The row then poisons the scope under its hold. The realm
// wakes the reads, and each answers the scope's refusal while the row still
// has the scope: the refusal the scope answers under its lock once the row
// let it go.
#[tokio::test(start_paused = true)]
async fn a_read_that_waits_for_a_scope_answers_its_refusal_when_the_scope_starts_to_refuse() {
    let (told, with_the_scope_free) =
        told_to_the_reads_that_wait_when(|realm, state| realm.poison(state, "a row's poison"))
            .await;
    assert!(
        told.values()
            .all(|answer| answer.starts_with("refused: ScopeRefused")),
        "every read answers the scope's refusal: {told:?}"
    );
    assert_eq!(
        differing(&told, &with_the_scope_free),
        Vec::<&str>::new(),
        "the refusal is the one the scope answers under its lock"
    );
}

// The same for a realm that loses its fence while reads wait for a scope:
// the realm wakes them, and each answers the realm's refusal while the row
// still has the scope.
#[tokio::test(start_paused = true)]
async fn a_read_that_waits_for_a_scope_answers_the_realms_refusal_when_the_realm_is_lost() {
    let (told, with_the_scope_free) = told_to_the_reads_that_wait_when(|realm, _state| {
        let _ = realm.poison_all("a row's loss of the fence".to_string());
    })
    .await;
    assert!(
        told.values()
            .all(|answer| answer.starts_with("refused: RealmRefused")),
        "every read answers the realm's refusal: {told:?}"
    );
    assert_eq!(
        differing(&told, &with_the_scope_free),
        Vec::<&str>::new(),
        "the refusal is the one every call answers once the realm is lost"
    );
}

/// A session whose document is over `bytes` long, with its runtime.
async fn long_committed_session(
    store: &SpiRuntimeStore,
    bytes: usize,
) -> (meerkat_core::Session, LogicalRuntimeId) {
    let mut session = meerkat_core::Session::new();
    let text = "a line of a long conversation. ".repeat(1024);
    for _ in 0..=(bytes / text.len()) {
        session.push(Message::User(UserMessage::text(text.clone())));
    }
    let runtime_id = LogicalRuntimeId::for_session(session.id());
    store
        .commit_session_snapshot(&runtime_id, snapshot_of(&session))
        .await
        .expect("the committed document");
    (session, runtime_id)
}

// A session whose stored authority has no document beside it: a damaged
// scope, whose rows on the host hold the authority and not the document.
// Memory's read of the decoded document answers a conflict there and its
// read of the bytes answers that there are none; a view could give only one
// of the two. Such a session's view is of its status alone, body in memory
// or not, and every read of its body answers as memory answers it under the
// scope's lock: the recorded calls show that none of them was answered by
// the view.
#[tokio::test(start_paused = true)]
async fn a_session_with_a_stored_authority_and_no_document_gets_no_view_of_its_body() {
    let host = Arc::new(TestHost::new());
    let opened = open(&host).await;
    let (_session, runtime_id, _base) = committed_session(&opened.1).await;
    let id = ScopeId::new(crate::store::spi::RUNTIME_FAMILY, runtime_id.0.clone());
    commit_one(
        &opened.0,
        &id,
        ScopeDelta::Changes(vec![("ss".into(), None)]),
    )
    .await
    .expect("the document's entry leaves the host");

    let (_realm, store) = reopen(&host, opened).await;
    let reads = committed_reads(&store, &runtime_id).await;
    assert!(
        store.runtime_loaded_for_test(&runtime_id.0).await,
        "the reads loaded the body"
    );
    assert!(
        store.has_committed_session_for_test(&runtime_id)
            && !store.has_committed_body_for_test(&runtime_id),
        "an authority without its document publishes no view of the body"
    );
    assert!(
        reads["load_committed_whole_blob_snapshot"]
            .starts_with("refused: SessionPersistenceAuthorityConflict"),
        "the decoded document answers the conflict, as memory does: {reads:?}"
    );
    assert_eq!(reads["load_committed_whole_blob_bytes"], "None");
    assert!(reads["load_whole_blob_store_authority"].starts_with("Some("));

    store.record_calls_for_test();
    let again = reads_of(&store, &runtime_id, &BODY_READS).await;
    assert!(
        store
            .recorded_calls_for_test()
            .iter()
            .all(|(_, from_the_view)| !from_the_view),
        "a read of the body was answered by the view"
    );
    assert_eq!(differing(&again, &reads), Vec::<&str>::new());
}

// The previous document during a save. While the save of a new document is
// with the host, memory holds the new document and a reader is told the
// previous one, which the view holds. Under 64 KiB, and with segmented
// documents, nothing else holds it: it is resident beside its successor
// until the batch settled, and let go then. A whole document of 64 KiB or
// more is held for that time by the journal's record of the committed value
// too, view or no view, so the view adds no document there.
#[tokio::test(start_paused = true)]
async fn the_previous_document_stays_resident_while_the_save_of_its_successor_is_with_the_host() {
    for (layout, bytes, other_holders) in [
        ("whole", 0_usize, 0_usize),
        ("whole", 2 * 1024 * 1024, 1),
        ("segmented", 2 * 1024 * 1024, 0),
    ] {
        let host = Arc::new(TestHost::new());
        host.declare_segmented_documents(layout == "segmented");
        let (_realm, store) = open_shared(&host).await;
        let (mut session, runtime_id) = long_committed_session(&store, bytes).await;
        let bytes_of = |store: Arc<SpiRuntimeStore>| {
            let runtime_id = runtime_id.clone();
            async move {
                store
                    .session_authority_ops()
                    .load_committed_whole_blob_bytes(&runtime_id)
                    .await
                    .expect("the committed bytes")
                    .expect("a committed document")
                    .0
            }
        };
        let previous = bytes_of(Arc::clone(&store)).await;

        let gate = hold_commits(&host);
        session.push(Message::User(UserMessage::text("the next turn")));
        let save = start_document_commit(&host, &store, &runtime_id, &session).await;
        let told = bytes_of(Arc::clone(&store)).await;
        assert!(
            Arc::ptr_eq(&told, &previous),
            "{layout}, {bytes}: a reader is told the previous document during the save"
        );
        drop(told);
        let in_memory = store
            .export_runtime_for_test(&runtime_id.0)
            .await
            .get("ss")
            .cloned()
            .expect("memory's document");
        assert!(
            !Arc::ptr_eq(&in_memory, &previous),
            "{layout}, {bytes}: memory already holds the new document"
        );
        // This row's own handle is one holder; the view is another.
        let beside_the_view = Arc::strong_count(&previous) - 2;
        eprintln!(
            "{layout} documents: while the save of its successor is with the host, the \
             previous document of {} bytes is held by the committed view and by \
             {beside_the_view} other holder(s)",
            previous.len()
        );
        assert_eq!(
            beside_the_view, other_holders,
            "{layout}, {bytes}: who else holds the previous document during the save"
        );

        release_commits(&host, &gate);
        save.await.unwrap().expect("the save lands");
        assert_eq!(
            Arc::strong_count(&previous),
            1,
            "{layout}, {bytes}: the previous document is let go once the batch settled"
        );
    }
}

// No copy of the document. The bytes a reader is told from the view are the
// allocation memory holds for the committed document: the view shares it.
#[tokio::test(start_paused = true)]
async fn the_committed_view_shares_the_committed_document_with_memory() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id) = long_committed_session(&store, 2 * 1024 * 1024).await;
    assert!(store.has_committed_session_for_test(&runtime_id));
    let (told, _) = store
        .session_authority_ops()
        .load_committed_whole_blob_bytes(&runtime_id)
        .await
        .expect("the bytes, from the view")
        .expect("a committed document");
    assert!(told.len() > 2 * 1024 * 1024);

    // Without a view the read asks memory again, under the scope it takes,
    // and is told the same allocation.
    store.drop_committed_session_for_test(&runtime_id);
    let (held, _) = store
        .session_authority_ops()
        .load_committed_whole_blob_bytes(&runtime_id)
        .await
        .expect("the bytes, from memory")
        .expect("a committed document");
    assert!(
        Arc::ptr_eq(&told, &held),
        "the view holds memory's own allocation of the document"
    );
}

/// The resident memory of this process, in bytes.
#[cfg(target_os = "linux")]
fn resident_bytes() -> usize {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("the process's statm");
    let pages: usize = statm
        .split_whitespace()
        .nth(1)
        .expect("the resident pages")
        .parse()
        .expect("a page count");
    pages * 4096
}

/// The resident memory one committed view of `runtime_id`'s session adds:
/// the growth of the process over [`MEASURED_VIEWS`] views built as the
/// adapter builds the one it publishes, divided by their number. Printed
/// with the length of the session's document and with what building one
/// view takes in this build, which is what a save adds to publish it.
#[cfg(target_os = "linux")]
async fn resident_bytes_per_view(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) -> usize {
    const MEASURED_VIEWS: usize = 32 * 1024;
    let document = store
        .session_authority_ops()
        .load_committed_whole_blob_bytes(runtime_id)
        .await
        .unwrap()
        .expect("a committed document")
        .0
        .len();
    let before = resident_bytes();
    let started = std::time::Instant::now();
    let views = store
        .committed_sessions_for_test(runtime_id, MEASURED_VIEWS)
        .await;
    let building = started.elapsed().as_nanos() / MEASURED_VIEWS as u128;
    assert_eq!(views.len(), MEASURED_VIEWS);
    let each = resident_bytes().saturating_sub(before) / MEASURED_VIEWS;
    eprintln!(
        "a committed view of a session whose document is {document} bytes long adds {each} \
         bytes of resident memory and takes {building} ns to build (measured over \
         {MEASURED_VIEWS} views)"
    );
    drop(views);
    each
}

// What a view costs, for a session with a short document. The row prints
// the figure; the bound says only that a view is a few kilobytes.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_committed_view_of_a_short_session_adds_a_few_kilobytes() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let each = resident_bytes_per_view(&store, &runtime_id).await;
    assert!(each < 8 * 1024, "{each} bytes per view");
}

// The same for a session whose document is over four megabytes long: the
// view costs what it costs for a short one, since it holds no document.
// Thirty-two thousand copies of the document would be over a hundred
// gigabytes.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_committed_view_of_a_long_session_adds_a_few_kilobytes_too() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id) = long_committed_session(&store, 4 * 1024 * 1024).await;
    store
        .commit_machine_lifecycle(&runtime_id, idle_lifecycle(&runtime_id), &[])
        .await
        .expect("the runtime is registered");
    let each = resident_bytes_per_view(&store, &runtime_id).await;
    assert!(each < 8 * 1024, "{each} bytes per view");
}

/// The resident memory one view of the status alone of `runtime_id` adds:
/// the growth of the process over [`MEASURED_STATUS_VIEWS`] such views,
/// each built as a read or a call builds the one it publishes, divided by
/// their number. Printed with `what`, which says what the id names, and
/// with the time it takes to build one in this build.
#[cfg(target_os = "linux")]
async fn resident_bytes_per_status_view(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    what: &str,
) -> usize {
    const MEASURED_STATUS_VIEWS: usize = 32 * 1024;
    let before = resident_bytes();
    let started = std::time::Instant::now();
    let views = store
        .committed_statuses_for_test(runtime_id, MEASURED_STATUS_VIEWS)
        .await;
    let building = started.elapsed().as_nanos() / MEASURED_STATUS_VIEWS as u128;
    assert_eq!(views.len(), MEASURED_STATUS_VIEWS);
    let each = resident_bytes().saturating_sub(before) / MEASURED_STATUS_VIEWS;
    eprintln!(
        "a view of the status alone of {what} adds {each} bytes of resident memory and takes \
         {building} ns to build (measured over {MEASURED_STATUS_VIEWS} views)"
    );
    drop(views);
    each
}

// What a session at rest costs once something asks about it: a view of its
// status alone, built by the first read or call that names the session, its
// body on the host. The row prints the bytes of resident memory one such
// view adds and the time it takes to build; the bound says only that it is
// under a few kilobytes.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_view_of_the_status_alone_adds_under_a_few_kilobytes() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    let (_session, runtime_id, _base) = committed_session(&store).await;
    let each = resident_bytes_per_status_view(&store, &runtime_id, "a session").await;
    assert!(each < 8 * 1024, "{each} bytes per view of the status alone");
}

// A read that names an id that is no session leaves a view too: what the
// status reads answer for that id, which is that there is none. The row
// prints what that view adds, under the same bound. It measures in a
// process of its own: memory another measurement let go is used again and
// would not show as growth.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_view_of_an_id_that_names_no_session_adds_under_a_few_kilobytes() {
    let host = Arc::new(TestHost::new());
    let (_realm, store) = open_shared(&host).await;
    // The id of a session nothing was ever saved for.
    let no_session = LogicalRuntimeId::for_session(meerkat_core::Session::new().id());
    assert!(
        store
            .load_runtime_session_catalog_entry(&no_session)
            .await
            .expect("the read of an id that names no session")
            .is_none()
    );
    assert!(
        store.has_committed_session_for_test(&no_session),
        "a read that names an id leaves a view of it, a session's or not"
    );
    let each =
        resident_bytes_per_status_view(&store, &no_session, "an id that names no session").await;
    assert!(
        each < 8 * 1024,
        "{each} bytes per view of an id that names no session"
    );
}
