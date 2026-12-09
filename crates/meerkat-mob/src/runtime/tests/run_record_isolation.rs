//! Run records in a run table that several mobs use. A mob's storage takes
//! any run store (`MobStorage::custom`), so a host can hand one SQLite run
//! table to the storage of several mobs. A record there that cannot be read
//! stops the build of the mob it belongs to after a restart, and of no other
//! mob.

use super::*;

/// The storage of one mob whose run table is `runs`, a table other mobs use
/// too. Every other store is the mob's own.
fn storage_over_shared_run_table(runs: Arc<dyn MobRunStore>) -> MobStorage {
    MobStorage::custom(
        Arc::new(InMemoryMobEventStore::new()),
        runs,
        Arc::new(InMemoryMobSpecStore::new()),
        Arc::new(InMemoryMobIdentityStore::new()),
        Arc::new(InMemoryMobIdentityStatusStore::new()),
    )
}

/// A finished run of `mob_id`, as the store's own writer takes it.
fn finished_run_of(mob_id: &MobId) -> MobRun {
    MobRun::authority_backed_for_steps(
        RunId::new(),
        mob_id.clone(),
        FlowId::from("flow-a"),
        [crate::ids::StepId::from("step-1")],
        MobRunStatus::Completed,
        serde_json::json!({}),
    )
    .expect("an authority-backed finished run")
}

/// A mob whose process has stopped: what a restart builds it from, and the
/// one run it holds.
struct StoppedMob {
    mob_id: MobId,
    storage: MobStorage,
    service: Arc<MockSessionService>,
    run_id: RunId,
}

impl StoppedMob {
    /// Create a mob over `runs`, give it one finished run, and stop its
    /// process the way a crash does.
    async fn with_one_finished_run(label: &str, runs: &Arc<dyn MobRunStore>) -> Self {
        let definition = with_unique_mob_id(sample_definition(), label);
        let mob_id = definition.id.clone();
        let storage = storage_over_shared_run_table(Arc::clone(runs));
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let handle = MobBuilder::new(definition, storage.clone())
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create a mob over the shared run table");
        let run = finished_run_of(&mob_id);
        let run_id = run.run_id.clone();
        storage
            .runs
            .create_run(run)
            .await
            .expect("store the mob's finished run");
        crash_stop_and_release_routes(handle).await;
        Self {
            mob_id,
            storage,
            service,
            run_id,
        }
    }

    /// Build the mob again from what it stored, as a restart does.
    async fn restart(&self) -> Result<MobHandle, MobError> {
        MobBuilder::for_resume(self.storage.clone())
            .with_session_service(self.service.clone())
            .resume()
            .await
    }
}

/// Put a run record of `mob_id` into the run table at `run_table` whose
/// status this build does not know, past the store's own writer. The document
/// is whole and says which mob the run belongs to; the record as a whole
/// cannot be read. Answers the record's run id.
fn plant_run_record_with_unknown_status(run_table: &std::path::Path, mob_id: &MobId) -> RunId {
    let run = finished_run_of(mob_id);
    let mut document = serde_json::to_value(&run).expect("the stored form of a run");
    document["status"] = serde_json::json!("a-status-this-build-does-not-know");
    rusqlite::Connection::open(run_table)
        .expect("open the run table")
        .execute(
            "INSERT INTO mob_runs (run_id, run_json) VALUES (?1, ?2)",
            rusqlite::params![
                run.run_id.to_string(),
                serde_json::to_vec(&document).expect("encode the record")
            ],
        )
        .expect("plant the record");
    run.run_id
}

/// Two mobs keep their runs in one run table, each has one finished run, and
/// a second record of the first mob cannot be read. After a restart the
/// second mob is built and lists its run. The first mob is not built: its
/// build fails as a store that cannot be read, and the cause names the
/// record.
#[tokio::test]
async fn a_run_record_that_cannot_be_read_stops_only_its_own_mobs_build() {
    let directory = tempfile::tempdir().expect("a directory for the run table");
    let run_table = directory.path().join("runs.db");
    let runs: Arc<dyn MobRunStore> = Arc::new(
        SqliteMobStores::open(&run_table)
            .expect("open the run table")
            .run_store(),
    );
    let orchard = StoppedMob::with_one_finished_run("orchard", &runs).await;
    let harbor = StoppedMob::with_one_finished_run("harbor", &runs).await;
    let unreadable = plant_run_record_with_unknown_status(&run_table, &orchard.mob_id);

    let built = harbor.restart().await.unwrap_or_else(|error| {
        panic!("a mob is built when its own run records can be read: {error}")
    });
    assert_eq!(
        built.status().await.expect("the built mob's status"),
        MobState::Running
    );
    let listed = built
        .list_runs(None)
        .await
        .expect("the built mob lists its runs");
    assert_eq!(
        listed
            .iter()
            .map(|run| run.run_id.clone())
            .collect::<Vec<_>>(),
        vec![harbor.run_id.clone()],
        "the built mob lists its one run and no other mob's"
    );
    built.shutdown().await.expect("shut the built mob down");

    let error = match orchard.restart().await {
        Ok(_) => panic!("a mob is not built over a run record of its own that cannot be read"),
        Err(error) => error,
    };
    assert_eq!(
        error.restore_quarantine_class(),
        crate::MobQuarantineClass::StoreUnreadable,
        "the build fails as a store that cannot be read: {error}"
    );
    let cause = error.to_string();
    assert!(
        cause.contains(&unreadable.to_string()) && cause.contains(orchard.mob_id.as_str()),
        "the cause names the run record and its mob: {cause}"
    );
}
