//! A create that answers an error leaves no mob behind: nothing of it
//! comes up at the next ask or at a restart, and the id is free again. A
//! create whose mob could not be destroyed again says so: its store is kept
//! as found and quarantined, and the id is not free. A create that meets a
//! store holding a mob it did not write leaves that store as it found it.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// [`restored_state`] under [`MobRestorePolicy::OnDemand`].
fn on_demand_state(svc: &Arc<MockSessionSvc>, root: &std::path::Path) -> Arc<MobMcpState> {
    Arc::new(
        MobMcpState::new(svc.clone(), meerkat_mob::MobControlPrincipal::Owner)
            .expect("runtime custody")
            .with_persistent_storage_root(Some(root.to_path_buf()))
            .with_mob_restore_policy(MobRestorePolicy::OnDemand),
    )
}

/// The mob store files under the persistent root `root`.
fn store_files(root: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root.join("mobs")) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.starts_with(MobMcpState::MOB_STORE_FILE_PREFIX) && name.ends_with(".db")
            })
        })
        .count()
}

/// A mob under `id` built outside every set: while it lives it holds the
/// supervisor name a create of `id` needs.
async fn hold_supervisor_name(svc: &Arc<MockSessionSvc>, id: &str) -> MobHandle {
    MobBuilder::new(explicit_definition(id), MobStorage::in_memory())
        .with_session_service(svc.clone())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("a mob built outside the set holds the supervisor name")
}

/// End the mob that holds the supervisor name.
async fn end_holder(holder: MobHandle) {
    holder
        .shutdown()
        .await
        .expect("the holder gives up the supervisor name");
}

/// End the process that runs `state`: every mob it serves gives up its
/// supervisor name.
async fn end_process(state: &MobMcpState) {
    for (mob_id, _) in state.mob_list().await.expect("the mobs of the process") {
        state
            .handle_for(&mob_id)
            .await
            .expect("predecessor mob handle")
            .shutdown()
            .await
            .expect("retire the predecessor supervisor route");
    }
}

/// Whether the set names `mob_id` anywhere: managed, held, quarantined or
/// known and not loaded.
async fn set_names(state: &MobMcpState, mob_id: &MobId) -> bool {
    let inventory = state.mob_inventory().await.expect("the inventory");
    inventory.managed.iter().any(|(id, _)| id == mob_id)
        || inventory.held.iter().any(|(id, _)| id == mob_id)
        || inventory
            .quarantined
            .iter()
            .any(|row| &row.mob_id == mob_id)
        || inventory.dormant.iter().any(|id| id == mob_id)
}

/// Install an activation hook that refuses while `refuse` is set.
fn refuse_activation_while(state: &MobMcpState, refuse: &Arc<AtomicBool>) {
    let refuse = Arc::clone(refuse);
    let hook: meerkat_mob::MobBeforeActivation = Arc::new(move |_handle| {
        let refused = refuse.load(Ordering::SeqCst);
        Box::pin(async move {
            if refused {
                Err(MobError::Internal(
                    "the host refuses to bind this mob".to_string(),
                ))
            } else {
                Ok(())
            }
        })
    });
    state
        .set_before_activation(hook)
        .expect("bind the activation hook");
}

fn is_name_refusal<T: std::fmt::Debug>(answer: &Result<T, MobError>) -> bool {
    matches!(answer, Err(MobError::ParticipantNameOccupied { .. }))
}

/// A create refused at its supervisor's name, while the holder still lives:
/// nothing is left, every further create answers the same refusal, and the
/// same create succeeds once the holder has ended, with no restore call in
/// between, as the refusal's own text says.
#[tokio::test]
async fn a_create_refused_at_the_name_leaves_nothing_while_the_holder_lives() {
    const MOB: &str = row_id!("refused-held");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let holder = hold_supervisor_name(&svc, MOB).await;

    let refused = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(is_name_refusal(&refused), "{refused:?}");
    assert_eq!(
        store_files(root.path()),
        0,
        "the refused create left a store file"
    );
    let again = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        is_name_refusal(&again),
        "a second create is refused at the name again, not by a mob the first left: {again:?}"
    );
    let status = state.mob_status(&mob_id).await;
    assert!(
        matches!(&status, Err(MobError::MobNotFound(_))),
        "no mob is under the id: {status:?}"
    );
    assert!(
        !set_names(&state, &mob_id).await,
        "the set names no mob under the id"
    );

    end_holder(holder).await;
    let created = state
        .mob_create_definition(explicit_definition(MOB))
        .await
        .expect("the same create succeeds once the holder has ended");
    assert_eq!(created, mob_id);
    assert_eq!(
        state.mob_status(&mob_id).await.expect("the created mob"),
        MobState::Running
    );
    end_process(&state).await;
}

/// The holder ends right after the refusal: the next create creates the
/// mob, and is not answered that a mob exists.
#[tokio::test]
async fn a_create_refused_at_the_name_is_not_found_created_at_the_next_ask() {
    const MOB: &str = row_id!("refused-freed");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let holder = hold_supervisor_name(&svc, MOB).await;
    let refused = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(is_name_refusal(&refused), "{refused:?}");
    end_holder(holder).await;

    assert!(
        !set_names(&state, &mob_id).await,
        "no mob came up from the refused create"
    );
    let created = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&created, Ok(created) if created == &mob_id),
        "the next create creates the mob: {created:?}"
    );
    assert_eq!(store_files(root.path()), 1, "the one mob has the one store");
    end_process(&state).await;
}

/// A restart after a create refused at the name restores nothing.
#[tokio::test]
async fn a_restart_restores_nothing_of_a_create_refused_at_the_name() {
    const MOB: &str = row_id!("refused-restart");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let mob_id = MobId::from(MOB);
    {
        let state = restored_state(&svc, root.path());
        let holder = hold_supervisor_name(&svc, MOB).await;
        let refused = state.mob_create_definition(explicit_definition(MOB)).await;
        assert!(is_name_refusal(&refused), "{refused:?}");
        end_holder(holder).await;
        end_process(&state).await;
    }
    let svc = Arc::new(svc.cold_restart().await);
    let restarted = restored_state(&svc, root.path());

    assert!(
        restarted
            .mob_list()
            .await
            .expect("the mobs read")
            .iter()
            .all(|(id, _)| id != &mob_id),
        "a restart restored a mob no create answered for"
    );
    assert!(
        !set_names(&restarted, &mob_id).await,
        "the restarted set names no mob under the id"
    );
    assert_eq!(
        store_files(root.path()),
        0,
        "no store file is under the root"
    );
}

/// A create that fails after its mob's creation was written (the host's
/// activation hook refuses): the caller is answered the hook's refusal,
/// nothing is left, and a retry is a create.
#[tokio::test]
async fn a_create_refused_after_its_creation_was_written_leaves_nothing() {
    const MOB: &str = row_id!("refused-late");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let refuse = Arc::new(AtomicBool::new(true));
    refuse_activation_while(&state, &refuse);

    let refused = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&refused, Err(MobError::Internal(message)) if message == "the host refuses to bind this mob"),
        "the caller is answered the hook's refusal: {refused:?}"
    );
    assert_eq!(
        store_files(root.path()),
        0,
        "the refused create left a store file"
    );
    assert!(
        !set_names(&state, &mob_id).await,
        "the set names no mob under the id"
    );

    refuse.store(false, Ordering::SeqCst);
    let created = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&created, Ok(created) if created == &mob_id),
        "the retry creates the mob: {created:?}"
    );
    end_process(&state).await;
}

/// A restart after such a create restores nothing either.
#[tokio::test]
async fn a_restart_restores_nothing_of_a_create_refused_after_its_creation_was_written() {
    const MOB: &str = row_id!("refused-late-restart");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let mob_id = MobId::from(MOB);
    {
        let state = restored_state(&svc, root.path());
        refuse_activation_while(&state, &Arc::new(AtomicBool::new(true)));
        let refused = state.mob_create_definition(explicit_definition(MOB)).await;
        assert!(refused.is_err(), "{refused:?}");
        end_process(&state).await;
    }
    let svc = Arc::new(svc.cold_restart().await);
    let restarted = restored_state(&svc, root.path());

    assert!(
        !set_names(&restarted, &mob_id).await,
        "a restart restored a mob no create answered for"
    );
    assert_eq!(
        store_files(root.path()),
        0,
        "no store file is under the root"
    );
}

/// Under the on-demand restore policy a refused create leaves no mob that
/// is known and not loaded: the next create creates the mob.
#[tokio::test]
async fn a_refused_create_leaves_no_dormant_mob_under_the_on_demand_policy() {
    const MOB: &str = row_id!("refused-on-demand");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = on_demand_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let holder = hold_supervisor_name(&svc, MOB).await;
    let refused = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(is_name_refusal(&refused), "{refused:?}");
    end_holder(holder).await;

    assert!(
        !set_names(&state, &mob_id).await,
        "the refused create left no mob the set knows"
    );
    let created = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&created, Ok(created) if created == &mob_id),
        "the next create creates the mob: {created:?}"
    );
    end_process(&state).await;
}

/// And a restart under that policy lists no such mob.
#[tokio::test]
async fn an_on_demand_restart_lists_nothing_of_a_refused_create() {
    const MOB: &str = row_id!("refused-on-demand-restart");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let mob_id = MobId::from(MOB);
    {
        let state = on_demand_state(&svc, root.path());
        let holder = hold_supervisor_name(&svc, MOB).await;
        let refused = state.mob_create_definition(explicit_definition(MOB)).await;
        assert!(is_name_refusal(&refused), "{refused:?}");
        end_holder(holder).await;
    }
    let svc = Arc::new(svc.cold_restart().await);
    let restarted = on_demand_state(&svc, root.path());

    assert!(
        !set_names(&restarted, &mob_id).await,
        "a restart lists a mob no create answered for"
    );
    assert_eq!(
        store_files(root.path()),
        0,
        "no store file is under the root"
    );
}

/// A mobpack create refused at the name leaves nothing, so the retry is a
/// create of its own: the host's create hook is asked for it again.
#[tokio::test]
async fn a_refused_mobpack_create_leaves_nothing_for_its_retry_to_adopt() {
    const MOB: &str = row_id!("refused-pack");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let hook: MobBeforeCreate = Arc::new(move |_request| {
        counted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    });
    state.set_before_create(hook).expect("bind the create hook");
    let identity = meerkat_mob::MobDefinitionSourceIdentity::mobpack("a".repeat(64), Vec::new());
    let holder = hold_supervisor_name(&svc, MOB).await;

    let refused = state
        .mob_create_from_mobpack(explicit_definition(MOB), BTreeMap::new(), identity.clone())
        .await;
    assert!(is_name_refusal(&refused), "{refused:?}");
    assert_eq!(
        store_files(root.path()),
        0,
        "the refused create left a store file"
    );
    end_holder(holder).await;

    let created = state
        .mob_create_from_mobpack(explicit_definition(MOB), BTreeMap::new(), identity)
        .await;
    assert!(
        matches!(&created, Ok(created) if created == &mob_id),
        "the retry creates the mob: {created:?}"
    );
    assert_eq!(
        asked.load(Ordering::SeqCst),
        2,
        "the retry is a create of its own: the host's create hook is asked for it"
    );
    end_process(&state).await;
}

/// A create whose mob could not be destroyed again answers the truth: its
/// store is kept as found and quarantined, the id is not free, and in this
/// process nothing starts the mob on its own. An explicit retry of the
/// store's restore and a destroy then clear it. The quarantine is this
/// process's record: a restart restores the kept store like any other,
/// which this row does not run.
///
/// The teardown is kept from completing without any timing: the hook that
/// refuses the create parks the next read of the mob's store, which is the
/// teardown's first step. While it is parked the create's own supervisor
/// route is already given up, so a mob built outside the set takes the
/// supervisor name, and the teardown's resume is then refused at that name.
#[tokio::test]
async fn a_create_whose_mob_could_not_be_destroyed_keeps_the_store_quarantined() {
    const MOB: &str = row_id!("refused-kept");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let store = MobMcpState::persistent_storage_path(
        &MobMcpState::persistent_mob_root(root.path()),
        &mob_id,
    );
    let refuse = Arc::new(AtomicBool::new(true));
    let hook_refuse = Arc::clone(&refuse);
    let (parked_tx, mut parked_rx) = tokio::sync::mpsc::unbounded_channel();
    let hook: meerkat_mob::MobBeforeActivation = Arc::new(move |_handle| {
        let refused = hook_refuse.load(Ordering::SeqCst);
        if refused {
            let _ = parked_tx.send(meerkat_mob::park_next_store_read_for_test(&store));
        }
        Box::pin(async move {
            if refused {
                Err(MobError::Internal(
                    "the host refuses to bind this mob".to_string(),
                ))
            } else {
                Ok(())
            }
        })
    });
    state
        .set_before_activation(hook)
        .expect("bind the activation hook");

    let take_the_name = async {
        let mut parked = parked_rx
            .recv()
            .await
            .expect("the hook parked the next read of the store");
        assert!(
            parked.opened().await,
            "the teardown's first read of the store is parked"
        );
        let holder = hold_supervisor_name(&svc, MOB).await;
        parked.release();
        holder
    };
    let (refused, holder) = tokio::join!(
        state.mob_create_definition(explicit_definition(MOB)),
        take_the_name
    );
    // The caller sees the quarantine of the kept store. Its cause is why
    // the mob could not be destroyed again; the create's own failure (the
    // hook's refusal) is in the host's log.
    let Err(MobError::MobQuarantined {
        mob_id: quarantined,
        class,
        cause,
    }) = &refused
    else {
        panic!("the create answers that its store is kept and quarantined: {refused:?}");
    };
    assert_eq!(quarantined, &mob_id);
    assert_eq!(*class, meerkat_mob::MobQuarantineClass::ResumeRefused);
    assert!(
        matches!(cause.as_ref(), MobError::ParticipantNameOccupied { .. }),
        "the cause is why the mob could not be destroyed again: {cause:?}"
    );
    assert_eq!(store_files(root.path()), 1, "the store is kept as found");
    let inventory = state.mob_inventory().await.expect("the inventory");
    assert!(
        inventory.quarantined.iter().any(|row| row.mob_id == mob_id),
        "the store is listed quarantined: {:?}",
        inventory.quarantined
    );
    assert!(
        inventory.managed.iter().all(|(id, _)| id != &mob_id),
        "no mob runs under the id"
    );

    refuse.store(false, Ordering::SeqCst);
    end_holder(holder).await;
    let again = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&again, Err(MobError::MobQuarantined { .. })),
        "the id is not free while the store is kept: {again:?}"
    );
    let status = state.mob_status(&mob_id).await;
    assert!(
        matches!(&status, Err(MobError::MobQuarantined { .. })),
        "a lookup does not start the mob: {status:?}"
    );

    let retried = state.mob_restore_retry(&mob_id).await;
    assert!(
        matches!(&retried, Ok(MobRestoreRetryOutcome::Restored)),
        "an explicit retry restores the kept store: {retried:?}"
    );
    state
        .mob_destroy(&mob_id)
        .await
        .expect("the restored mob is destroyed");
    let created = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&created, Ok(created) if created == &mob_id),
        "the id is free again after the destroy: {created:?}"
    );
    end_process(&state).await;
}

/// A create that meets a store holding a mob it did not write leaves that
/// store as it found it. The set looks for a store under the id when it
/// takes the id, and opens its store afterwards; the host's create hook
/// runs between the two. Here the hook plays another writer: it builds a
/// mob under the same id over a store file at the create's place and ends
/// that mob's actor again. The create then opens a store that holds a mob,
/// and the store refuses a second creation. The file is neither destroyed
/// nor removed: it is listed under its id in the same step, so the id is
/// not free, and a lookup loads the mob the other writer made.
#[tokio::test]
async fn a_create_over_a_store_another_writer_filled_keeps_that_store_as_found() {
    const MOB: &str = row_id!("refused-other-writer");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(MOB);
    let store = MobMcpState::persistent_storage_path(
        &MobMcpState::persistent_mob_root(root.path()),
        &mob_id,
    );
    let placed = Arc::new(std::sync::Mutex::new(None));
    let asked = Arc::new(AtomicBool::new(false));

    let hook_svc = svc.clone();
    let hook_placed = Arc::clone(&placed);
    let hook_asked = Arc::clone(&asked);
    let hook: MobBeforeCreate = Arc::new(move |_request| {
        let svc = hook_svc.clone();
        let store = store.clone();
        let placed = Arc::clone(&hook_placed);
        let first = !hook_asked.swap(true, Ordering::SeqCst);
        Box::pin(async move {
            if !first {
                return Ok(());
            }
            if let Some(directory) = store.parent() {
                std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
            }
            let storage = MobStorage::persistent(&store).map_err(|error| error.to_string())?;
            let other = MobBuilder::new(explicit_definition(MOB), storage)
                .with_session_service(svc)
                .allow_ephemeral_sessions(true)
                .create()
                .await
                .map_err(|error| error.to_string())?;
            let incarnation = other.incarnation();
            other.shutdown().await.map_err(|error| error.to_string())?;
            *placed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(incarnation);
            Ok(())
        })
    });
    state.set_before_create(hook).expect("bind the create hook");

    let refused = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(
            &refused,
            Err(MobError::StorageError(source))
                if matches!(
                    source.downcast_ref::<meerkat_mob::MobStoreError>(),
                    Some(meerkat_mob::MobStoreError::MobDefinitionAlreadyCreated {
                        mob_id: created,
                    }) if created == &mob_id
                )
        ),
        "the store refuses a second creation over the mob it holds: {refused:?}"
    );
    let placed = placed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the hook put the other writer's mob at the place");
    assert_eq!(
        store_files(root.path()),
        1,
        "the store the other writer filled is kept"
    );
    let inventory = state.mob_inventory().await.expect("the inventory");
    assert!(
        inventory.dormant.iter().any(|id| id == &mob_id),
        "the store is listed under its id, known and not loaded: {:?}",
        inventory.dormant
    );
    assert!(
        inventory.quarantined.iter().all(|row| row.mob_id != mob_id),
        "the store is not quarantined: the create did not write its mob"
    );
    assert!(
        inventory.managed.iter().all(|(id, _)| id != &mob_id),
        "nothing of the create runs under the id"
    );

    let again = state.mob_create_definition(explicit_definition(MOB)).await;
    assert!(
        matches!(&again, Err(MobError::MobAlreadyExists(id)) if id == &mob_id),
        "the id is not free: {again:?}"
    );
    let handle = state
        .handle_for(&mob_id)
        .await
        .expect("a lookup loads the mob the other writer made");
    assert_eq!(
        handle.incarnation(),
        placed,
        "the mob at the place is the other writer's own: neither destroyed nor replaced"
    );
    drop(handle);
    end_process(&state).await;
}

/// Nothing changes for a create that succeeds: the mob runs, and a restart
/// restores the same mob.
#[tokio::test]
async fn a_create_that_succeeds_is_restored_by_a_restart_as_before() {
    const MOB: &str = row_id!("created");
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let mob_id = MobId::from(MOB);
    let incarnation = {
        let state = restored_state(&svc, root.path());
        state
            .mob_create_definition(explicit_definition(MOB))
            .await
            .expect("the create succeeds");
        let incarnation = state
            .handle_for(&mob_id)
            .await
            .expect("the created mob")
            .incarnation();
        end_process(&state).await;
        incarnation
    };
    let svc = Arc::new(svc.cold_restart().await);
    let restarted = restored_state(&svc, root.path());

    let handle = restarted
        .handle_for(&mob_id)
        .await
        .expect("the restart restores the created mob");
    assert_eq!(handle.status().await.expect("status"), MobState::Running);
    assert_eq!(
        handle.incarnation(),
        incarnation,
        "the restored mob is the mob the create started"
    );
    drop(handle);
    end_process(&restarted).await;
}
