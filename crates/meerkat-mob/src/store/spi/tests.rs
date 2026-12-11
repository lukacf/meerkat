//! Rows for the mob host store adapter, unrun until the candidate's
//! validation.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_core::host_store::{
    AcquireMode, CommitBatch, CommitId, FenceGrant, FenceTiming, FenceToken, HeadPage, HostStore,
    HostStoreError, Row, RowIndex, ScopeConflict, ScopeHead, ScopeKind, ScopeName, ScopeRef,
    ScopeVersion, VersionedHead,
};
use meerkat_runtime::store::spi::{SpiRealm, SpiRealmConfig};

use super::*;

/// One scope of the in-test host store.
#[derive(Debug, Clone)]
struct HostScope {
    version: ScopeVersion,
    commit_id: CommitId,
    head: Vec<u8>,
    first: u64,
    next: u64,
    rows: BTreeMap<u64, Row>,
}

/// What one committed batch looked like.
#[derive(Debug, Clone)]
struct BatchRecord {
    scopes: Vec<ScopeRef>,
    payload: usize,
}

#[derive(Debug, Default)]
struct HostState {
    token: u64,
    scopes: BTreeMap<ScopeRef, HostScope>,
    landed: HashSet<String>,
    batches: Vec<BatchRecord>,
    fail_next_commit: Option<HostStoreError>,
    /// Scopes the host loads as a typed conflict at their version, as a
    /// store that met obligation 4 at load does, and lists per scope.
    conflicted: BTreeMap<ScopeRef, ScopeVersion>,
}

/// A host store meeting every obligation at commit: versions are checked
/// (Conflict), lower tokens refused (FencedOut), commit ids idempotent.
#[derive(Debug, Default)]
struct MemoryHost {
    state: StdMutex<HostState>,
    /// The fence timing it declares; the default when unset.
    timing: Option<FenceTiming>,
    /// When set, every commit waits here until notified.
    commit_gate: StdMutex<Option<Arc<tokio::sync::Notify>>>,
    /// Commits that started, counted before they wait at the gate.
    commits_started: std::sync::atomic::AtomicU64,
}

impl MemoryHost {
    fn state(&self) -> std::sync::MutexGuard<'_, HostState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn fail_next_commit(&self, error: HostStoreError) {
        self.state().fail_next_commit = Some(error);
    }

    fn batches(&self) -> Vec<BatchRecord> {
        self.state().batches.clone()
    }

    #[cfg_attr(not(feature = "runtime-adapter"), allow(dead_code))]
    fn with_timing(timing: FenceTiming) -> Self {
        Self {
            timing: Some(timing),
            ..Self::default()
        }
    }

    fn set_commit_gate(&self, gate: Option<Arc<tokio::sync::Notify>>) {
        *self
            .commit_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = gate;
    }

    /// Make the only scope whose name starts with `prefix` load as a typed
    /// conflict at its version from now on: a superseded writer's late batch
    /// was folded at that version. Answers its name.
    fn conflict(&self, prefix: &str) -> String {
        let mut state = self.state();
        let matching: Vec<(ScopeRef, ScopeVersion)> = state
            .scopes
            .iter()
            .filter(|(scope, _)| scope.name.as_str().starts_with(prefix))
            .map(|(scope, stored)| (scope.clone(), stored.version))
            .collect();
        let [(scope, version)] = matching.as_slice() else {
            panic!("exactly one scope starts with {prefix}: {matching:?}");
        };
        state.conflicted.insert(scope.clone(), *version);
        scope.name.as_str().to_string()
    }

    fn conflict_of(&self, scope: &ScopeRef) -> Option<HostStoreError> {
        self.state()
            .conflicted
            .get(scope)
            .map(|version| HostStoreError::Conflict {
                scope: scope.clone(),
                current: Some(*version),
            })
    }

    /// The conflict of the scope named `name` is repaired in the store: one
    /// of its two batches was kept, and the scope loads and lists as usual.
    fn repair(&self, name: &str) {
        self.state()
            .conflicted
            .retain(|scope, _| scope.name.as_str() != name);
    }
}

#[async_trait]
impl HostStore for MemoryHost {
    async fn acquire_fence(&self, _mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let mut state = self.state();
        state.token += 1;
        Ok(FenceGrant {
            token: FenceToken::new(state.token),
            superseded_lease: Duration::ZERO,
        })
    }

    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        let state = self.state();
        if token.get() < state.token {
            return Err(HostStoreError::FencedOut {
                current: FenceToken::new(state.token),
            });
        }
        Ok(())
    }

    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        if let Some(conflict) = self.conflict_of(scope) {
            return Err(conflict);
        }
        Ok(self.state().scopes.get(scope).map(|stored| VersionedHead {
            version: stored.version,
            commit_id: stored.commit_id.clone(),
            head: stored.head.clone(),
        }))
    }

    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        let state = self.state();
        let mut heads: Vec<ScopeHead> = state
            .scopes
            .iter()
            .filter(|(scope, _)| {
                scope.kind == kind && after.is_none_or(|after| &scope.name > after)
            })
            .map(|(scope, stored)| ScopeHead {
                name: scope.name.clone(),
                head: VersionedHead {
                    version: stored.version,
                    commit_id: stored.commit_id.clone(),
                    head: stored.head.clone(),
                },
            })
            .collect();
        heads.sort_by(|left, right| {
            left.name
                .as_str()
                .as_bytes()
                .cmp(right.name.as_str().as_bytes())
        });
        let next = (heads.len() > limit).then(|| heads[limit - 1].name.clone());
        heads.truncate(limit);
        let (conflicted, heads): (Vec<ScopeHead>, Vec<ScopeHead>) =
            heads.into_iter().partition(|entry| {
                state
                    .conflicted
                    .contains_key(&ScopeRef::new(kind, entry.name.clone()))
            });
        let conflicts = conflicted
            .into_iter()
            .map(|entry| ScopeConflict::new(entry.name, entry.head.version, Vec::new()))
            .collect();
        Ok(HeadPage::new(heads, next).with_conflicts(conflicts))
    }

    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        if let Some(conflict) = self.conflict_of(scope) {
            return Err(conflict);
        }
        let state = self.state();
        let Some(stored) = state.scopes.get(scope) else {
            return Ok(Vec::new());
        };
        if from.get() < stored.first {
            return Err(HostStoreError::Invalid(format!(
                "{scope}: row {from} was dropped"
            )));
        }
        Ok(stored
            .rows
            .range(from.get()..)
            .take(limit)
            .map(|(_, row)| row.clone())
            .collect())
    }

    fn fence_timing(&self) -> FenceTiming {
        self.timing.unwrap_or_default()
    }

    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        self.commits_started
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let gate = self
            .commit_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(gate) = gate {
            gate.notified().await;
        }
        let mut state = self.state();
        if let Some(error) = state.fail_next_commit.take() {
            return Err(error);
        }
        if state.landed.contains(batch.commit_id().as_str()) {
            return Ok(());
        }
        if batch.fence().get() < state.token {
            return Err(HostStoreError::FencedOut {
                current: FenceToken::new(state.token),
            });
        }
        for update in batch.updates() {
            let current = state.scopes.get(&update.scope).map(|stored| stored.version);
            if current != update.previous {
                return Err(HostStoreError::Conflict {
                    scope: update.scope.clone(),
                    current,
                });
            }
        }
        for update in batch.updates() {
            if update.delete {
                state.scopes.remove(&update.scope);
                continue;
            }
            let stored = state
                .scopes
                .entry(update.scope.clone())
                .or_insert_with(|| HostScope {
                    version: update.next,
                    commit_id: batch.commit_id().clone(),
                    head: Vec::new(),
                    first: 0,
                    next: 0,
                    rows: BTreeMap::new(),
                });
            if let Some(truncate) = update.truncate_after {
                stored.rows.retain(|index, _| *index < truncate.get());
                stored.next = stored.next.min(truncate.get());
            }
            if let Some(drop_before) = update.drop_before {
                stored.rows.retain(|index, _| *index >= drop_before.get());
                stored.first = stored.first.max(drop_before.get().min(stored.next));
            }
            for row in &update.append {
                let index = stored.next;
                stored.rows.insert(index, row.clone());
                stored.next += 1;
            }
            if let Some(head) = &update.head {
                stored.head = head.clone();
            }
            stored.version = update.next;
            stored.commit_id = batch.commit_id().clone();
        }
        state.landed.insert(batch.commit_id().as_str().to_string());
        state.batches.push(BatchRecord {
            scopes: batch
                .updates()
                .iter()
                .map(|update| update.scope.clone())
                .collect(),
            payload: batch.payload_bytes(),
        });
        Ok(())
    }
}

/// One process over the host: its realm, its mob host, one open storage.
struct Process {
    stores: SpiMobStores,
    _mobs: SpiMobStoreHost,
    _realm: Arc<SpiRealm>,
}

async fn start(host: &Arc<MemoryHost>, key: &str) -> Process {
    let dyn_host: Arc<dyn HostStore> = Arc::clone(host) as Arc<dyn HostStore>;
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("open the realm");
    let mobs = SpiMobStoreHost::for_realm(&realm)
        .await
        .expect("claim the mob families");
    let stores = mobs.open(key).await.expect("open the storage");
    Process {
        stores,
        _mobs: mobs,
        _realm: realm,
    }
}

/// Every entry of every scope of the storage, from the in-memory state.
async fn full_export(stores: &SpiMobStores) -> BTreeMap<String, Vec<u8>> {
    let bundle = &stores.bundle;
    let mut out = BTreeMap::new();
    for (name, bytes) in bundle.mob_image().await.expect("mob image") {
        out.insert(format!("mb:{name}"), bytes.to_vec());
    }
    for (name, bytes) in bundle.identity_image().await.expect("identity image") {
        out.insert(format!("mbi:{name}"), bytes.to_vec());
    }
    for (name, bytes) in bundle.run_image().await.expect("run image") {
        out.insert(format!("mbr:{name}"), bytes.to_vec());
    }
    for (name, bytes) in bundle.status_image().await.expect("status image") {
        out.insert(format!("mbs:{name}"), bytes.to_vec());
    }
    out
}

/// Export, restart the process over the same host, and require the exact
/// same export from the reloaded storage.
async fn restart_and_compare(host: &Arc<MemoryHost>, key: &str, process: Process) -> Process {
    let before = full_export(&process.stores).await;
    drop(process);
    let reopened = start(host, key).await;
    assert_eq!(
        full_export(&reopened.stores).await,
        before,
        "a reopen must load exactly what the process served"
    );
    reopened
}

fn event(kind: MobEventKind, timestamp: Option<DateTime<Utc>>) -> NewMobEvent {
    NewMobEvent {
        mob_id: MobId::from("mob"),
        timestamp,
        kind,
    }
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn reopen_restores_the_exact_export_after_each_mutating_call() {
    let host = Arc::new(MemoryHost::default());
    let mut process = start(&host, "mob").await;

    // Events.
    let storage = process.stores.storage();
    for _ in 0..3 {
        storage
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    process = restart_and_compare(&host, "mob", process).await;

    // A spec.
    let storage = process.stores.storage();
    storage
        .specs
        .put_spec(&MobId::from("mob"), &MobDefinition::explicit("mob"), None)
        .await
        .expect("put spec");
    process = restart_and_compare(&host, "mob", process).await;

    // A flow run.
    let storage = process.stores.storage();
    let run = MobRun::authority_backed_for_steps(
        RunId::new(),
        MobId::from("mob"),
        FlowId::from("flow-a"),
        [StepId::from("step-1")],
        MobRunStatus::Pending,
        serde_json::json!({"a": 1}),
    )
    .expect("sample run");
    storage.runs.create_run(run).await.expect("create run");
    process = restart_and_compare(&host, "mob", process).await;

    // Runtime metadata.
    let storage = process.stores.storage();
    storage
        .runtime_metadata
        .put_member_event_cursor(
            &MobId::from("mob"),
            &MobMemberEventCursorRecord {
                agent_identity: "worker-1".to_string(),
                host_id: String::new(),
                host_binding_generation: None,
                member_session_id: String::new(),
                generation: 1,
                fence_token: None,
                next_seq: 7,
            },
        )
        .await
        .expect("put cursor");
    process = restart_and_compare(&host, "mob", process).await;

    // Prune, then clear (a finished destroy).
    let storage = process.stores.storage();
    storage
        .events
        .prune(Utc::now() + chrono::Duration::minutes(1))
        .await
        .expect("prune");
    process = restart_and_compare(&host, "mob", process).await;
    let storage = process.stores.storage();
    storage.events.clear().await.expect("clear");
    let process = restart_and_compare(&host, "mob", process).await;
    assert!(
        process
            .stores
            .storage()
            .events
            .replay_all()
            .await
            .expect("replay")
            .is_empty()
    );
}

/// A host's record in the journal is an entry of the host store's event
/// group under its own cursor. It is committed with the append that wrote
/// it, whether events follow it or not, a reopen loads it, the event reads
/// pass over it, and the journal's cursor sequence goes on past it.
#[tokio::test]
async fn a_host_record_in_the_journal_is_committed_and_survives_a_reopen() {
    let keep = || crate::event::NewMobJournalRecord {
        mob_id: MobId::from("mob"),
        timestamp: None,
        kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
    };
    let cursors = |events: &[MobEvent]| events.iter().map(|event| event.cursor).collect::<Vec<_>>();
    let host = Arc::new(MemoryHost::default());
    let mut process = start(&host, "mob").await;

    // An event, a record, an event.
    let storage = process.stores.storage();
    storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("append");
    let first = storage
        .events
        .append_record(keep())
        .await
        .expect("append the record");
    storage
        .events
        .append(event(MobEventKind::MobStopped, None))
        .await
        .expect("append");
    assert_eq!(
        first.cursor, 2,
        "the record takes the journal's next cursor"
    );
    process = restart_and_compare(&host, "mob", process).await;

    let storage = process.stores.storage();
    let journal = storage.events.replay_journal().await.expect("the journal");
    assert_eq!(
        journal.records,
        vec![first.clone()],
        "the reopen loads the record"
    );
    assert_eq!(cursors(&journal.events), vec![1, 3]);
    assert_eq!(
        cursors(&storage.events.replay_all().await.expect("the event replay")),
        vec![1, 3],
        "the event replay passes over the record"
    );
    assert_eq!(
        cursors(&storage.events.poll(0, 10).await.expect("a poll")),
        vec![1, 3],
        "a poll passes over the record"
    );

    // A record as the journal's last row: the append that wrote it commits
    // it, with no event after it.
    let last = storage
        .events
        .append_record(keep())
        .await
        .expect("append the record");
    assert_eq!(last.cursor, 4);
    assert_eq!(storage.events.latest_cursor().await.expect("latest"), 4);
    process = restart_and_compare(&host, "mob", process).await;

    let storage = process.stores.storage();
    let journal = storage.events.replay_journal().await.expect("the journal");
    assert_eq!(journal.records, vec![first, last]);
    assert_eq!(storage.events.latest_cursor().await.expect("latest"), 4);
    let next = storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("append");
    assert_eq!(
        next.cursor, 5,
        "the next event takes the cursor after the record"
    );
    println!(
        "host store journal after two reopens: events at cursors {:?}, records at cursors \
         {:?}, the next event at cursor {}",
        cursors(&journal.events),
        journal
            .records
            .iter()
            .map(|record| record.cursor)
            .collect::<Vec<_>>(),
        next.cursor,
    );
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn a_write_over_two_scopes_commits_one_batch() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let bundle = Arc::clone(&process.stores.bundle);
    let before = host.batches().len();
    let run = MobRun::authority_backed_for_steps(
        RunId::new(),
        MobId::from("mob"),
        FlowId::from("flow-a"),
        [StepId::from("step-1")],
        MobRunStatus::Pending,
        serde_json::json!({}),
    )
    .expect("sample run");
    let run_id = run.run_id.clone();
    let touch = Touch {
        events: Some(EventsTouch::Appended),
        run: Some(run_id),
        ..Touch::default()
    };
    let inner = Arc::clone(&bundle);
    bundle
        .write(touch, async move {
            inner
                .events
                .append(event(MobEventKind::MobCompleted, None))
                .await?;
            inner.runs.create_run(run).await
        })
        .await
        .expect("write");
    let batches = host.batches();
    assert_eq!(batches.len(), before + 1, "one batch, not one per scope");
    let last = batches.last().expect("a batch");
    assert!(last.scopes.iter().any(|scope| scope.kind == ScopeKind::Mob));
    assert!(
        last.scopes
            .iter()
            .any(|scope| scope.kind == ScopeKind::Record)
    );
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn an_event_append_writes_only_the_new_event() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("append");
    storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("append");
    let early = host.batches().last().expect("a batch").payload;
    for _ in 0..200 {
        storage
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let late = host.batches().last().expect("a batch").payload;
    assert!(
        late <= early + 64,
        "the 202nd append carried {late} bytes against {early} for the 2nd"
    );
}

/// The creation of the mob `mob` and its binding to an owner session, as a
/// create hands the two to the store.
fn creation_with_owner_binding() -> (NewMobEvent, NewMobEvent) {
    (
        event(
            MobEventKind::MobCreated {
                definition: Box::new(MobDefinition::explicit("mob")),
            },
            None,
        ),
        event(
            MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id: meerkat_core::SessionId::new(),
                destroy_on_owner_archive: true,
                implicit_delegation_mob: false,
            },
            None,
        ),
    )
}

/// The cursor of each of the journal's events and whether it is the
/// creation, the owner binding or another event.
async fn journal_cursors_and_kinds(storage: &crate::MobStorage) -> Vec<(u64, &'static str)> {
    storage
        .events
        .replay_all()
        .await
        .expect("read the journal")
        .iter()
        .map(|event| {
            let kind = match &event.kind {
                MobEventKind::MobCreated { .. } => "MobCreated",
                MobEventKind::MobOwnerBridgeSessionBound { .. } => "MobOwnerBridgeSessionBound",
                _ => "another event",
            };
            (event.cursor, kind)
        })
        .collect()
}

/// The creation of a mob bound to an owner session leaves the process in
/// one batch: the mob's `MobCreated`, its owner binding and its creation
/// record. A reopen over the same host reads the creation with its binding.
#[tokio::test]
async fn a_creation_and_its_owner_binding_commit_in_one_batch() {
    use crate::store::private::MobEventStoreSealed as _;

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let before = host.batches().len();
    let (created, owner_binding) = creation_with_owner_binding();
    storage
        .events
        .append_creation(
            created,
            Some(owner_binding),
            meerkat_core::service::MobIncarnationId::mint(),
            &crate::MobProvenance::Host,
        )
        .await
        .expect("append the creation with its owner binding");
    assert_eq!(
        host.batches().len(),
        before + 1,
        "the creation, its owner binding and its record leave in one batch"
    );
    drop(storage);

    let reopened = restart_and_compare(&host, "mob", process).await;
    let storage = reopened.stores.storage();
    assert_eq!(
        journal_cursors_and_kinds(&storage).await,
        [(1, "MobCreated"), (2, "MobOwnerBridgeSessionBound")],
        "a reopen reads the creation, then its owner binding"
    );
    assert!(
        storage
            .events
            .creation_record()
            .await
            .expect("read the creation record")
            .is_some(),
        "a reopen reads the creation record"
    );
}

/// When the host refuses that batch, nothing of the creation is stored: a
/// reopen over the same host reads no event and no creation record.
#[tokio::test]
async fn a_creation_whose_batch_the_host_refuses_stores_neither_event() {
    use crate::store::private::MobEventStoreSealed as _;

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let (created, owner_binding) = creation_with_owner_binding();
    host.fail_next_commit(HostStoreError::Invalid("refused by the test".to_string()));
    let refused = storage
        .events
        .append_creation(
            created,
            Some(owner_binding),
            meerkat_core::service::MobIncarnationId::mint(),
            &crate::MobProvenance::Host,
        )
        .await;
    assert!(
        matches!(refused, Err(MobStoreError::WriteFailed(_))),
        "the host refuses the creation's batch: {refused:?}"
    );
    drop(storage);
    drop(process);

    let reopened = start(&host, "mob").await;
    let storage = reopened.stores.storage();
    assert_eq!(
        journal_cursors_and_kinds(&storage).await,
        Vec::<(u64, &'static str)>::new(),
        "a reopen reads neither the creation nor its owner binding"
    );
    assert_eq!(
        storage
            .events
            .creation_record()
            .await
            .expect("read the creation record"),
        None,
        "a reopen reads no creation record"
    );
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn a_failed_batch_poisons_its_scopes_and_only_them() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let mut live = storage.events.subscribe().expect("subscribe");
    host.fail_next_commit(HostStoreError::Invalid("refused by the test".to_string()));
    let refused = storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await;
    assert!(matches!(refused, Err(MobStoreError::WriteFailed(_))));
    assert!(
        live.try_recv().is_err(),
        "a subscriber never sees an event its batch did not commit"
    );
    let read = storage.events.replay_all().await;
    assert!(
        matches!(&read, Err(MobStoreError::ReadFailed(detail)) if detail.contains("poisoned")),
        "the poisoned mob scope refuses reads: {read:?}"
    );
    // Another scope of the same storage still serves.
    storage
        .specs
        .get_spec(&MobId::from("mob"))
        .await
        .expect_err("specs share the poisoned mob scope");
    storage
        .runs
        .get_run(&RunId::new())
        .await
        .expect("the run scope is not poisoned");
    // Another storage still writes.
    let other = SpiMobStoreHost::for_realm(&process._realm)
        .await
        .expect("the same host")
        .open("other")
        .await
        .expect("open another storage");
    other
        .storage()
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("another storage appends");
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn subscribers_receive_committed_events_in_cursor_order() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let mut live = storage.events.subscribe().expect("subscribe");
    for _ in 0..3 {
        storage
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let mut cursors = Vec::new();
    while let Ok(received) = live.try_recv() {
        cursors.push(received.cursor);
    }
    assert_eq!(cursors, vec![1, 2, 3]);
}

/// From every cursor, a poll and a member binding journal tail read of
/// `storage` answer exactly what a scan of its whole log answers.
async fn assert_cursor_reads_match_a_scan(storage: &crate::MobStorage) {
    let log = storage.events.replay_all().await.expect("replay the log");
    let last = log.last().map_or(0, |event| event.cursor);
    for after in 0..=last + 1 {
        for limit in [1, 4, 100] {
            let polled = storage
                .events
                .poll(after, limit)
                .await
                .expect("poll")
                .iter()
                .map(|event| event.cursor)
                .collect::<Vec<_>>();
            let scanned = log
                .iter()
                .filter(|event| event.cursor > after)
                .take(limit)
                .map(|event| event.cursor)
                .collect::<Vec<_>>();
            assert_eq!(polled, scanned, "a poll after {after} with limit {limit}");
        }
    }
    let journal = storage
        .identity_member
        .clone()
        .expect("the host store storage has the identity member store");
    let mob_id = MobId::from("mob");
    let whole = journal
        .read_member_binding_journal(&mob_id)
        .await
        .expect("read the whole journal");
    for from_cursor in 0..=last + 1 {
        let tail = journal
            .read_member_binding_journal_from(&mob_id, from_cursor)
            .await
            .expect("read the journal tail");
        let expected = whole
            .events
            .iter()
            .filter(|event| event.cursor >= from_cursor)
            .map(|event| event.cursor)
            .collect::<Vec<_>>();
        assert_eq!(
            tail.events
                .iter()
                .map(|event| event.cursor)
                .collect::<Vec<_>>(),
            expected,
            "the journal tail from {from_cursor}"
        );
        assert_eq!(tail.intent_rows, whole.intent_rows);
    }
}

// Unrun until the candidate's validation.
// The host store adapter's cursor reads find their first event by binary
// search over the served log: a poll and a journal tail read answer what a
// scan answers, on the storage that appended the log and on the storage a
// reopen loads it into.
#[tokio::test]
async fn cursor_reads_answer_what_a_scan_answers_before_and_after_a_reopen() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    for _ in 0..9 {
        storage
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    assert_cursor_reads_match_a_scan(&storage).await;
    drop(storage);
    let reopened = restart_and_compare(&host, "mob", process).await;
    assert_cursor_reads_match_a_scan(&reopened.stores.storage()).await;
}

// Unrun until the candidate's validation.
#[tokio::test]
async fn the_mob_families_are_claimed_once_per_realm() {
    let host = Arc::new(MemoryHost::default());
    {
        let process = start(&host, "mob").await;
        process
            .stores
            .storage()
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let dyn_host: Arc<dyn HostStore> = Arc::clone(&host) as Arc<dyn HostStore>;
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("reopen the realm");
    let first = SpiMobStoreHost::for_realm(&realm).await.expect("first");
    let second = SpiMobStoreHost::for_realm(&realm).await.expect("second");
    assert!(Arc::ptr_eq(&first.inner, &second.inner));
    let listed = second.stored_mobs();
    assert!(
        listed.iter().any(|stored| stored.storage_key == "mob"),
        "a second claim must not hide stored mobs: {listed:?}"
    );
}

// A storage whose mob scope the store reports conflicted is listed by the
// claim as quarantined, the conflict and the repair in its cause, not as a
// stored mob with its summary; opening it refuses, and a storage beside it
// opens.
#[tokio::test]
async fn a_storage_whose_scope_is_conflicted_is_listed_quarantined() {
    let host = Arc::new(MemoryHost::default());
    for storage_key in ["mob", "neighbour"] {
        let process = start(&host, storage_key).await;
        process
            .stores
            .storage()
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let name = host.conflict("mb:rmob~");
    let dyn_host: Arc<dyn HostStore> = Arc::clone(&host) as Arc<dyn HostStore>;
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("the realm opens beside the conflicted scope");
    let mobs = SpiMobStoreHost::for_realm(&realm)
        .await
        .expect("the mob families claim");
    let listed = mobs.stored_mobs();
    let quarantined = listed
        .iter()
        .find(|stored| stored.storage_key == "mob")
        .expect("the quarantined storage is listed");
    assert!(
        quarantined.quarantined.as_deref().is_some_and(|cause| {
            cause.contains(&name) && cause.contains("repair the scope in the store")
        }),
        "listed as quarantined: {quarantined:?}"
    );
    assert_eq!(quarantined.unreadable, None, "{quarantined:?}");
    assert!(mobs.open("mob").await.is_err(), "opening it refuses");
    let neighbour = listed
        .iter()
        .find(|stored| stored.storage_key == "neighbour")
        .expect("the neighbour is listed");
    assert_eq!(neighbour.quarantined, None);
    mobs.open("neighbour")
        .await
        .expect("the storage beside it opens");
}

// A storage whose mob scope the store reports conflicted is listed
// quarantined and refuses to open, typed with the quarantine. Once the scope
// is repaired in the store and the realm reopened, the host finds the
// storage listed as a stored mob again, and it opens with what it held.
#[tokio::test]
async fn a_quarantined_storage_lists_and_opens_again_after_a_repair_and_a_reopen() {
    let host = Arc::new(MemoryHost::default());
    {
        let process = start(&host, "mob").await;
        process
            .stores
            .storage()
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let name = host.conflict("mb:rmob~");
    let dyn_host: Arc<dyn HostStore> = Arc::clone(&host) as Arc<dyn HostStore>;
    {
        let realm = SpiRealm::open(Arc::clone(&dyn_host), SpiRealmConfig::default())
            .await
            .expect("the realm opens beside the conflicted scope");
        let mobs = SpiMobStoreHost::for_realm(&realm)
            .await
            .expect("the mob families claim");
        let listed = mobs.stored_mobs();
        let stored = listed
            .iter()
            .find(|stored| stored.storage_key == "mob")
            .expect("the storage is listed");
        assert!(
            stored.quarantined.is_some(),
            "listed quarantined: {stored:?}"
        );
        match mobs.open("mob").await {
            Err(MobStoreError::ReadFailed(message)) => assert!(
                message.contains("quarantined") && message.contains(&name),
                "opening it refuses with the quarantine: {message}"
            ),
            other => panic!("opening a quarantined storage refuses: {:?}", other.err()),
        }
    }

    host.repair(&name);
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("the realm reopens after the repair");
    let mobs = SpiMobStoreHost::for_realm(&realm)
        .await
        .expect("the mob families claim");
    let listed = mobs.stored_mobs();
    let stored = listed
        .iter()
        .find(|stored| stored.storage_key == "mob")
        .expect("the storage is listed");
    assert_eq!(stored.quarantined, None, "{stored:?}");
    assert_eq!(stored.unreadable, None, "{stored:?}");
    let opened = mobs.open("mob").await.expect("the repaired storage opens");
    let events = opened
        .storage()
        .events
        .replay_all()
        .await
        .expect("its log replays");
    assert_eq!(events.len(), 1, "it holds what it held: {events:?}");
}

// A storage key over 200 bytes is hashed in its scope names, so when the
// store reports its only scope conflicted the realm knows that scope by its
// store name alone, and no head names the key. The storage is still listed:
// typed, as quarantined, under that name, the conflict and the repair in its
// cause, and opening that name refuses with the quarantine instead of
// creating a storage. The neighbour lists and opens as usual.
#[tokio::test]
async fn a_quarantined_storage_whose_key_its_scope_names_hash_is_listed_by_that_name() {
    let host = Arc::new(MemoryHost::default());
    let long = "m".repeat(250);
    for storage_key in [long.as_str(), "neighbour"] {
        let process = start(&host, storage_key).await;
        process
            .stores
            .storage()
            .events
            .append(event(MobEventKind::MobCompleted, None))
            .await
            .expect("append");
    }
    let name = host.conflict("mb:h");
    let dyn_host: Arc<dyn HostStore> = Arc::clone(&host) as Arc<dyn HostStore>;
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("the realm opens beside the conflicted scope");
    let quarantined = realm.quarantined_scopes();
    assert_eq!(quarantined.len(), 1, "{name} is quarantined");
    let scope = quarantined[0].scope.clone();
    let mobs = SpiMobStoreHost::for_realm(&realm)
        .await
        .expect("the mob families claim");
    let listed = mobs.stored_mobs();
    let stored = listed
        .iter()
        .find(|stored| stored.storage_key == scope)
        .unwrap_or_else(|| {
            panic!("the hashed storage is listed by its scope's name, not left out: {listed:?}")
        });
    assert!(
        stored.quarantined.as_deref().is_some_and(|cause| {
            cause.contains(&name) && cause.contains("repair the scope in the store")
        }),
        "listed as quarantined: {stored:?}"
    );
    match mobs.open(&scope).await {
        Err(MobStoreError::ReadFailed(message)) => assert!(
            message.contains("quarantined") && message.contains(&name),
            "opening it refuses with the quarantine: {message}"
        ),
        other => panic!("opening the listed name refuses: {:?}", other.err()),
    }
    let neighbour = listed
        .iter()
        .find(|stored| stored.storage_key == "neighbour")
        .expect("the neighbour is listed");
    assert_eq!(neighbour.quarantined, None);
    mobs.open("neighbour")
        .await
        .expect("the storage beside it opens");
}

// Unrun until the candidate's validation.
#[test]
fn entries_of_an_unknown_format_are_refused() {
    let newer = br#"{"v":2,"d":{"mob_id":null,"finalized":false}}"#;
    assert!(matches!(
        decode_single::<MobMetaV1>(newer),
        Err(MobStoreError::ReadFailed(_))
    ));
    let current = encode_single(&MobMetaV1 {
        mob_id: None,
        finalized: true,
    })
    .expect("encode");
    assert_eq!(
        decode_single::<MobMetaV1>(&current).expect("decode"),
        MobMetaV1 {
            mob_id: None,
            finalized: true
        }
    );
}

// Unrun until the candidate's validation.
#[test]
fn keyed_entry_names_are_injective_and_verified() {
    let left = hashed_name(G_SUPERVISOR, &MobId::from("a/b")).expect("name");
    let right = hashed_name(G_SUPERVISOR, &MobId::from("a")).expect("name");
    assert_ne!(left, right);
    let mut body: BTreeMap<String, EntryBytes> = BTreeMap::new();
    body.insert(
        right,
        encode_keyed(&MobId::from("a/b"), &1_u64).expect("encode"),
    );
    assert!(
        decode_group::<MobId, u64>(&body, G_SUPERVISOR).is_err(),
        "an entry whose name does not hash from its key is refused"
    );
}

/// A running run, the completed state its terminal CAS moves to, and the
/// authority input of that move.
fn running_run() -> (
    MobRun,
    RunId,
    flow_run::State,
    flow_run::State,
    mob_dsl::MobMachineInput,
) {
    let run = MobRun::authority_backed_for_steps(
        RunId::new(),
        MobId::from("mob"),
        FlowId::from("flow-a"),
        [StepId::from("step-1")],
        MobRunStatus::Running,
        serde_json::json!({"a": 1}),
    )
    .expect("an authority-backed run");
    let run_id = run.run_id.clone();
    let expected_flow_state = run.flow_state.clone();
    let (completed, input) = run
        .flow_run_command_projection_for_test(
            crate::run::MobMachineFlowRunCommand::TerminalizeCompleted(
                crate::run::flow_run::inputs::TerminalizeCompleted {},
            ),
        )
        .expect("the completed run state");
    (run, run_id, expected_flow_state, completed, input)
}

fn flow_completed(run_id: &RunId) -> NewMobEvent {
    event(
        MobEventKind::FlowCompleted {
            run_id: run_id.clone(),
            flow_id: FlowId::from("flow-a"),
            structured_output: None,
        },
        None,
    )
}

// Unrun until the candidate's validation. The terminal run snapshot and
// its terminal event commit in ONE batch over the run and mob scopes, as
// the SQLite store commits them in one transaction.
#[tokio::test]
async fn a_terminal_run_and_its_event_commit_in_one_batch() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let (run, run_id, expected_flow_state, completed, input) = running_run();
    storage.runs.create_run(run).await.expect("create the run");
    let before = host.batches().len();
    let stored = storage
        .runs
        .cas_run_snapshot_and_append_terminal_event_with_authority(
            &run_id,
            MobRunStatus::Running,
            &expected_flow_state,
            MobRunStatus::Completed,
            &completed,
            vec![input.clone()],
            storage.events.as_ref(),
            flow_completed(&run_id),
        )
        .await
        .expect("the terminal commit");
    assert!(stored.is_some(), "the winning CAS commits the event");
    let batches = host.batches();
    assert_eq!(
        batches.len(),
        before + 1,
        "one batch for the run and its event"
    );
    let kinds: HashSet<ScopeKind> = batches[before]
        .scopes
        .iter()
        .map(|scope| scope.kind)
        .collect();
    assert!(
        kinds.contains(&ScopeKind::Mob) && kinds.contains(&ScopeKind::Record),
        "{kinds:?}"
    );
    // A lost CAS appends nothing and writes nothing.
    let lost = storage
        .runs
        .cas_run_snapshot_and_append_terminal_event_with_authority(
            &run_id,
            MobRunStatus::Running,
            &expected_flow_state,
            MobRunStatus::Completed,
            &completed,
            vec![input],
            storage.events.as_ref(),
            flow_completed(&run_id),
        )
        .await
        .expect("a lost CAS is not an error");
    assert!(lost.is_none());
    assert_eq!(host.batches().len(), before + 1);
    // Both sides survive a restart together.
    let process = restart_and_compare(&host, "mob", process).await;
    let storage = process.stores.storage();
    let run = storage
        .runs
        .get_run(&run_id)
        .await
        .expect("read the run")
        .expect("the run");
    assert_eq!(run.status, MobRunStatus::Completed);
    let events = storage.events.replay_all().await.expect("replay");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(&event.kind, MobEventKind::FlowCompleted { .. }))
            .count(),
        1
    );
}

// Unrun until the candidate's validation. A terminal event refused after its
// run's terminal snapshot won in memory commits neither side: the run and
// mob scopes are poisoned instead of the run committing alone.
#[tokio::test]
async fn a_refused_terminal_event_commits_neither_side() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let (run, run_id, expected_flow_state, completed, input) = running_run();
    storage.runs.create_run(run).await.expect("create the run");
    let before = host.batches().len();
    process.stores.bundle.events.fail_next_terminal_append();
    let refused = storage
        .runs
        .cas_run_snapshot_and_append_terminal_event_with_authority(
            &run_id,
            MobRunStatus::Running,
            &expected_flow_state,
            MobRunStatus::Completed,
            &completed,
            vec![input],
            storage.events.as_ref(),
            flow_completed(&run_id),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(host.batches().len(), before, "nothing reached the host");
    assert!(
        storage.runs.get_run(&run_id).await.is_err(),
        "the run scope is poisoned"
    );
    assert!(
        storage.events.replay_all().await.is_err(),
        "the mob scope is poisoned"
    );
    // A restart serves what the host holds: the run still running, and no
    // terminal event.
    drop(storage);
    drop(process);
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let run = storage
        .runs
        .get_run(&run_id)
        .await
        .expect("read the run")
        .expect("the run");
    assert_eq!(run.status, MobRunStatus::Running);
    assert!(
        storage
            .events
            .replay_all()
            .await
            .expect("replay")
            .iter()
            .all(|event| !matches!(&event.kind, MobEventKind::FlowCompleted { .. }))
    );
}

// Unrun until the candidate's validation. A write dropped while its
// batch is in flight still lands it, publishes its event and records the
// scope's witness, so the next call neither conflicts nor refuses the scope
// as changed outside its lock.
#[tokio::test]
async fn a_write_dropped_during_its_commit_settles_and_the_scope_serves() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let mut live = storage.events.subscribe().expect("subscribe");
    let gate = Arc::new(tokio::sync::Notify::new());
    host.set_commit_gate(Some(Arc::clone(&gate)));
    let started = host
        .commits_started
        .load(std::sync::atomic::Ordering::Acquire);
    let append = {
        let events = Arc::clone(&storage.events);
        tokio::spawn(async move { events.append(event(MobEventKind::MobCompleted, None)).await })
    };
    while host
        .commits_started
        .load(std::sync::atomic::Ordering::Acquire)
        == started
    {
        tokio::task::yield_now().await;
    }
    append.abort();
    assert!(append.await.expect_err("aborted").is_cancelled());
    host.set_commit_gate(None);
    gate.notify_one();
    // The next call waits for the scope's lock until the handed-off commit
    // settled, then finds the witness it recorded.
    storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("the next append commits on top of the dropped one");
    let replayed = storage.events.replay_all().await.expect("the scope serves");
    assert_eq!(replayed.len(), 2);
    assert_eq!(
        live.try_recv().expect("the dropped write's event").cursor,
        1
    );
    assert_eq!(live.try_recv().expect("the next event").cursor, 2);
    let process = restart_and_compare(&host, "mob", process).await;
    assert_eq!(
        process
            .stores
            .storage()
            .events
            .replay_all()
            .await
            .expect("replay")
            .len(),
        2
    );
}

// Unrun until the candidate's validation. The identity write fence of
// a host store realm declares the host's longest commit as its Backoff
// retry bound, and answers Backoff while a commit holds the identity scope.
#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn the_identity_write_fence_declares_the_hosts_longest_commit() {
    use meerkat_runtime::{
        RuntimeStoreError, RuntimeStoreWriteFence, RuntimeStoreWriteFenceOutcome,
    };

    struct Admit;
    impl RuntimeStoreWriteFence for Admit {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            operation().map(|()| RuntimeStoreWriteFenceOutcome::Applied)
        }
    }

    let timing = FenceTiming::default()
        .try_with_max_commit_latency(Duration::from_secs(10))
        .expect("a 10 s longest commit");
    let host = Arc::new(MemoryHost::with_timing(timing));
    let process = start(&host, "mob").await;
    let bundle = &process.stores.bundle;
    let fence = stores::SpiIdentityRuntimeWriteFence::over(bundle, Arc::new(Admit));
    assert_eq!(fence.backoff_retry_bound(), Duration::from_secs(10));
    let held = bundle.realm.cell(&bundle.identity_scope).lock_owned().await;
    assert!(matches!(
        fence.execute_if_current(Box::new(|| Ok::<(), RuntimeStoreError>(()))),
        Ok(RuntimeStoreWriteFenceOutcome::Backoff { .. })
    ));
    drop(held);
    assert!(matches!(
        fence.execute_if_current(Box::new(|| Ok::<(), RuntimeStoreError>(()))),
        Ok(RuntimeStoreWriteFenceOutcome::Applied)
    ));
}

/// Every field the stored event codec keeps beyond the public event
/// contract survives a reopen of the host store's mob storage: a member's
/// bridge ref, placed spawn, identity intent digest, peer endpoint, direct
/// fence, the rotation that seated it and the session the read names for
/// it; a recovered binding's session and endpoint; a retirement's endpoint,
/// topology mark and the rotation it carries out; a retired incarnation's
/// session, cause, entry and rotation; an abandoned respawn's runtime and
/// fence. A restarted mob rebuilds its roster and topology from them, and
/// the journal read its facts.
///
/// RED (before the codec stores the journal read's facts): the reopen loses
/// the seat's rotation and the retirement's facts.
#[tokio::test]
async fn a_reopen_keeps_every_replay_only_event_field() {
    use crate::event::{MemberSessionBindingRecoveredEvent, MemberSpawnedEvent};
    use crate::ids::{AgentIdentity, AgentRuntimeId, Generation, PlacedSpawnId, ProfileName};
    use meerkat_contracts::wire::supervisor_bridge::{
        BridgeDirectMemberFence, BridgeDirectRuntimeSessionToken,
    };
    use meerkat_core::comms::{PeerId, TrustedPeerDescriptor};
    use meerkat_core::types::SessionId;

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let identity = AgentIdentity::from("worker");
    let generation = Generation::INITIAL;
    let runtime = AgentRuntimeId::initial(identity.clone());
    let fence = crate::ids::FenceToken::new(1);
    let session = SessionId::new();
    let pubkey = [7; 32];
    let endpoint = TrustedPeerDescriptor::unsigned_with_pubkey(
        "mob/worker/worker",
        PeerId::from_ed25519_pubkey(&pubkey).to_string(),
        pubkey,
        "inproc://mob/worker/worker",
    )
    .expect("member peer endpoint");
    let mut spawned = MemberSpawnedEvent::new(
        identity.clone(),
        generation,
        fence,
        runtime.clone(),
        ProfileName::from("worker"),
    )
    .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(session.clone())))
    .with_identity_intent_authority_digest(Some("sha256:intent".to_string()))
    .with_placed_spawn_id(Some(PlacedSpawnId::new()))
    .with_member_peer_endpoint(Some(endpoint.clone()))
    .with_direct_member_fence(Some(BridgeDirectMemberFence {
        mob_id: "mob".to_string(),
        agent_identity: identity.to_string(),
        generation: generation.get(),
        fence_token: 1,
        member_session_id: session.to_string(),
        runtime_session_token: BridgeDirectRuntimeSessionToken::new(),
    }))
    .with_history_unavailable(Some(crate::runtime::HistoryUnavailable::new(
        SessionId::new(),
    )));
    spawned.seat_rotation = Some(crate::runtime::SeatRotation::fresh_life_after(
        Generation::new(7),
    ));
    spawned.seat_session = Some(SessionId::new());
    let kinds = vec![
        MobEventKind::MemberSpawned(spawned),
        MobEventKind::MemberSessionBindingRecovered(
            MemberSessionBindingRecoveredEvent::new(
                identity.clone(),
                runtime.clone(),
                session.clone(),
            )
            .with_member_peer_endpoint(Some(endpoint.clone())),
        ),
        MobEventKind::MemberRetirementStarted {
            agent_identity: identity.clone(),
            agent_runtime_id: runtime.clone(),
            generation,
            role: ProfileName::from("worker"),
            releasing: Some(session.clone()),
            session_id: Some(session.clone()),
            retiring_peer_endpoint: Some(endpoint),
            preserve_machine_topology: true,
            rotation: Some(Box::new(crate::runtime::MemberRotationRecord {
                target: crate::runtime::RotationTarget::FreshSession,
                session_id: SessionId::new(),
                peer_endpoint: None,
                successor: crate::runtime::RotationSuccessor {
                    generation: Generation::new(generation.get() + 1),
                    profile: ProfileName::from("worker"),
                    runtime_mode: crate::MobRuntimeMode::TurnDriven,
                    labels: std::collections::BTreeMap::new(),
                    continuity_intent: crate::runtime::SpawnContinuityIntent::Ephemeral,
                    effective_profile_override: None,
                    effective_model_override: None,
                    definition_wiring: crate::DefinitionWiring::Applies,
                    kickoff_notices: crate::KickoffNotices::WiredPeers,
                    kickoff_prompt: Some("start over".into()),
                    objective_id: None,
                    seat_build_inputs: None,
                    spawned_by: None,
                    resume_from_role: None,
                },
            })),
            cause: Some(crate::runtime::MemberRetirementCause::Unlisted),
        },
        MobEventKind::MemberRetired {
            agent_identity: identity.clone(),
            generation,
            role: ProfileName::from("worker"),
            session_archived: true,
            facts: crate::event::MemberRetiredFacts {
                session_id: Some(session),
                cause: Some(crate::runtime::MemberRetirementCause::Unlisted),
                identity_entry: Some(crate::runtime::IdentityEntryOrigin::Declared),
                unknown_identity_entry: None,
                rotation: Some(crate::runtime::RetiredRotation::new(
                    crate::runtime::RotationTarget::FreshSession,
                    Generation::new(generation.get() + 1),
                    ProfileName::from("lead"),
                )),
                identity_ended: true,
                jobs_not_ended: Some(vec!["job-a".to_string()]),
            },
        },
        MobEventKind::RespawnTopologyAbandoned {
            agent_identity: identity,
            generation,
            agent_runtime_id: Some(runtime),
            fence_token: Some(fence),
        },
    ];
    let storage = process.stores.storage();
    for kind in &kinds {
        storage
            .events
            .append(event(kind.clone(), None))
            .await
            .expect("append the event");
    }
    drop(storage);
    drop(process);

    let reopened = start(&host, "mob").await;
    let replayed: Vec<MobEventKind> = reopened
        .stores
        .storage()
        .events
        .replay_all()
        .await
        .expect("replay the events")
        .into_iter()
        .map(|event| event.kind)
        .collect();
    assert_eq!(
        replayed, kinds,
        "a reopen replays every replay-only field of the stored events"
    );
}

/// A seat row's seat record survives the storage whole: the append, a write
/// that is no append, the image a checkpoint writes from the loaded log, and
/// a reopen. Members of the record this build does not know are kept as
/// stored.
#[tokio::test]
async fn a_seat_record_survives_a_checkpoint_a_later_write_and_a_reopen() {
    use crate::event::MemberSpawnedEvent;
    use crate::ids::{AgentIdentity, AgentRuntimeId, Generation, ProfileName};
    use meerkat_core::types::SessionId;

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let identity = AgentIdentity::from("worker");
    let record: crate::runtime::StoredSeatLineage = serde_json::from_value(serde_json::json!({
        "recorded_by": "shell",
        "kind": "a_later_kind",
        "a_later_member": { "kept": [1, 2] },
    }))
    .expect("a stored record");
    let spawned = MemberSpawnedEvent::new(
        identity.clone(),
        Generation::INITIAL,
        crate::ids::FenceToken::new(1),
        AgentRuntimeId::initial(identity),
        ProfileName::from("worker"),
    )
    .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(SessionId::new())))
    .with_seat_lineage(Some(record.clone()));
    let storage = process.stores.storage();
    storage
        .events
        .append(event(MobEventKind::MemberSpawned(spawned), None))
        .await
        .expect("append the seat row");
    // A write that is no append.
    storage
        .specs
        .put_spec(&MobId::from("mob"), &MobDefinition::explicit("mob"), None)
        .await
        .expect("put the spec");
    drop(storage);

    let holds_the_record = |image: &BTreeMap<String, Vec<u8>>| {
        image
            .values()
            .filter(|bytes| {
                bytes
                    .windows(b"a_later_member".len())
                    .any(|window| window == b"a_later_member")
            })
            .count()
    };
    assert_eq!(
        holds_the_record(&full_export(&process.stores).await),
        1,
        "the image a checkpoint writes holds the record as stored"
    );
    let reopened = restart_and_compare(&host, "mob", process).await;
    assert_eq!(holds_the_record(&full_export(&reopened.stores).await), 1);
    let replayed = reopened
        .stores
        .storage()
        .events
        .replay_all()
        .await
        .expect("replay the events");
    let stored: Vec<_> = replayed
        .iter()
        .filter_map(|event| match &event.kind {
            MobEventKind::MemberSpawned(spawned) => Some(spawned.seat_lineage().cloned()),
            _ => None,
        })
        .collect();
    assert_eq!(stored, vec![Some(record)]);
}

/// An event entry a pre-release build of this storage wrote in the public
/// event form, without the stored codec's schema version, is refused with an
/// error that names that form and asks for the mob to be recreated: it lacks
/// the fields a restart needs, so it is never read without them.
#[test]
fn a_pre_release_event_entry_is_refused_as_such() {
    let event = MobEvent {
        cursor: 1,
        timestamp: Utc::now(),
        mob_id: MobId::from("mob"),
        kind: MobEventKind::MobCompleted,
    };
    let entry = encode_single(&event).expect("encode the public event form");
    let error =
        decode_journal_entry(&event_name(1), &entry).expect_err("the public form is refused");
    let MobStoreError::ReadFailed(message) = &error else {
        panic!("a read failure: {error:?}");
    };
    assert!(
        message.contains("written by a pre-release 0.9.5 build")
            && message.contains("recreate the mob"),
        "{message}"
    );
}

// ---------------------------------------------------------------------------
// Created identity entries' rows in the identity intents group
// ---------------------------------------------------------------------------

/// A sealed created entry's row of `name` in the mob `mob`.
fn created_record(
    name: &str,
    presence: crate::identity::CreatedIdentityPresence,
) -> crate::identity::CreatedIdentityRecord {
    crate::identity::CreatedIdentityRecord::sealed(
        MobId::from("mob"),
        AgentIdentity::from(name),
        1,
        presence,
        crate::identity::CreatedIdentityProvenance::new(format!("create-{name}"), 1),
    )
    .expect("a sealed created row")
}

/// Write the identity intents group with `edit` applied to the in-memory
/// identity state, as a write that touches every intent does.
async fn write_intents(
    process: &Process,
    edit: impl FnOnce(&mut crate::store::in_memory::IdentityAuthorityState) + Send + 'static,
) {
    let bundle = Arc::clone(&process.stores.bundle);
    let target = Arc::clone(&bundle);
    bundle
        .write(
            Touch {
                intents: true,
                ..Touch::default()
            },
            async move {
                let mut aggregate = target.events.aggregate.write().await;
                edit(&mut aggregate.identity);
                Ok(())
            },
        )
        .await
        .expect("the intents group is written");
}

/// Every created entry's row of the mob, as its created identity scan reads
/// it.
async fn created_rows(
    store: &dyn MobIdentityStore,
) -> BTreeMap<AgentIdentity, crate::identity::CreatedIdentityObservation> {
    let mut rows = BTreeMap::new();
    let mut after = None;
    loop {
        let page = store
            .scan_created_identities_page(&MobId::from("mob"), after.as_ref(), 2)
            .await
            .expect("the created scan answers");
        rows.extend(page.observations);
        match page.next {
            Some(next) => after = Some(next),
            None => return rows,
        }
    }
}

/// The created entries' rows round-trip on every built-in store: a present
/// entry, one pending its host's preparation and a removed entry's
/// tombstone read back as written, from the in-memory store, from a SQLite
/// store reopened over its file, and from a host store reopened over its
/// host.
#[tokio::test]
async fn created_rows_round_trip_on_sqlite_memory_and_host_store() {
    use crate::identity::{CreatedIdentityObservation, CreatedIdentityPresence};

    let written = [
        created_record("present", CreatedIdentityPresence::Present),
        created_record(
            "pending",
            CreatedIdentityPresence::PendingPreparation {
                attempt: 2,
                constructed: false,
            },
        ),
        created_record("removed", CreatedIdentityPresence::Removed),
    ];
    let expected: BTreeMap<AgentIdentity, CreatedIdentityObservation> = written
        .iter()
        .map(|record| {
            (
                record.agent_identity.clone(),
                CreatedIdentityObservation::Created(record.clone()),
            )
        })
        .collect();

    let memory = crate::store::InMemoryMobIdentityStore::new();
    for record in written.clone() {
        memory
            .put_created_identity(record)
            .await
            .expect("the in-memory store keeps the row");
    }
    assert_eq!(created_rows(&memory).await, expected, "in memory");

    let dir = tempfile::tempdir().expect("a store directory");
    let path = dir.path().join("mob.db");
    {
        let stores = crate::store::SqliteMobStores::open(&path).expect("open the store");
        let store = stores.identity_store();
        for record in &written {
            store
                .put_identity_row_for_test(
                    &record.mob_id,
                    &record.agent_identity,
                    serde_json::to_vec(record).expect("encode the row"),
                )
                .await
                .expect("the SQLite store keeps the row");
        }
    }
    let reopened = crate::store::SqliteMobStores::open(&path).expect("reopen the store");
    assert_eq!(
        created_rows(&reopened.identity_store()).await,
        expected,
        "on SQLite, after a reopen"
    );

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let rows = written.clone();
    write_intents(&process, move |identity| {
        for record in rows {
            identity.created.insert(
                (record.mob_id.clone(), record.agent_identity.clone()),
                record,
            );
        }
    })
    .await;
    let process = restart_and_compare(&host, "mob", process).await;
    assert_eq!(
        created_rows(process.stores.storage().identity.as_ref()).await,
        expected,
        "on a host store, after a reopen"
    );
}

/// A row a later build wrote into a host store's identity intents group, in
/// a schema this build cannot decode, fails closed for its identity alone:
/// the mob still opens, a created entry's row and the other identities read
/// as before, that identity reads unreadable to the intent reader and to
/// the created identity scan, and no identity-first mutation acts on it.
#[tokio::test]
async fn a_later_build_row_on_a_host_store_reads_unreadable_for_that_identity_alone() {
    use crate::identity::{CreatedIdentityObservation, CreatedIdentityPresence};

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let created = created_record("created", CreatedIdentityPresence::Present);
    let later_key = (MobId::from("mob"), AgentIdentity::from("later"));
    let later_entry = encode_keyed(
        &later_key,
        &serde_json::json!({"schema_version": 3, "a_later_field": true}),
    )
    .expect("a later build's entry");
    let stored = later_entry.to_vec();
    let created_row = created.clone();
    write_intents(&process, move |identity| {
        identity.created.insert(
            (
                created_row.mob_id.clone(),
                created_row.agent_identity.clone(),
            ),
            created_row,
        );
        identity.unreadable_intents.insert(
            later_key,
            crate::store::in_memory::RawIntentRow {
                stored,
                created_domain: true,
                detail: "written by a later build".to_string(),
            },
        );
    })
    .await;
    drop(process);

    let reopened = start(&host, "mob").await;
    let store = reopened.stores.storage().identity;
    let rows = created_rows(store.as_ref()).await;
    assert_eq!(
        rows.get(&AgentIdentity::from("created")),
        Some(&CreatedIdentityObservation::Created(created))
    );
    assert!(matches!(
        rows.get(&AgentIdentity::from("later")),
        Some(CreatedIdentityObservation::Unreadable { .. })
    ));
    assert!(matches!(
        store
            .observe_identity_intent(&MobId::from("mob"), &AgentIdentity::from("later"))
            .await
            .expect("the intent reader answers"),
        IdentityStoredObservation::Unsupported { .. }
    ));
    assert!(matches!(
        store
            .observe_identity_intent(&MobId::from("mob"), &AgentIdentity::from("absent"))
            .await
            .expect("the intent reader answers"),
        IdentityStoredObservation::Missing
    ));

    // No identity-first mutation acts on the later build's row or on the
    // created entry's, and neither entry changes.
    let mob_id = MobId::from("mob");
    let before = full_export(&reopened.stores).await;
    for name in ["later", "created"] {
        let identity = AgentIdentity::from(name);
        let (adoption, compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            &format!("adopt-{name}"),
            meerkat_core::SessionId::new(),
        );
        let declaration = match &compiled.intent {
            crate::identity::IdentityIntent::Present { member, .. } => {
                member.material.member_tool_declaration()
            }
            crate::identity::IdentityIntent::Absent { .. } => {
                panic!("the adoption fixture compiles a present intent")
            }
        };
        let tool_declaration = crate::identity::ApplyMemberToolDeclaration {
            mob_id: mob_id.clone(),
            agent_identity: identity.clone(),
            request_id: crate::identity::MemberToolMutationId::new(format!("tools-{name}"))
                .expect("a mutation id"),
            expected_intent_revision: 1,
            declaration,
            convergence: crate::identity::IdentityConvergenceMode::CancelActive,
        };
        let resolution = crate::identity::ResolveIdentityConvergenceBlock {
            mob_id: mob_id.clone(),
            agent_identity: identity.clone(),
            request_id: crate::identity::IdentityConvergenceResolutionId::new(format!(
                "resolve-{name}"
            ))
            .expect("a resolution id"),
            expected_desired_revision: 1,
            observed_active_revision: 1,
            convergence: crate::identity::IdentityConvergenceMode::CancelActive,
        };
        assert!(
            matches!(
                store
                    .adopt_member_identity_declaration(&adoption, &compiled)
                    .await,
                Err(MobStoreError::IdentityAuthorityBlocked { .. })
            ),
            "{name}: the adoption is refused"
        );
        assert!(
            matches!(
                store.apply_member_tool_declaration(&tool_declaration).await,
                Err(MobStoreError::IdentityAuthorityBlocked { .. })
            ),
            "{name}: the member tool declaration is refused"
        );
        assert!(
            matches!(
                store
                    .resolve_identity_convergence_block(&resolution, 1)
                    .await,
                Err(MobStoreError::IdentityAuthorityBlocked { .. })
            ),
            "{name}: the convergence resolution is refused"
        );
    }
    let after = full_export(&reopened.stores).await;
    for name in ["later", "created"] {
        let entry = format!(
            "mbi:{}",
            hashed_name(G_INTENT, &(mob_id.clone(), AgentIdentity::from(name)))
                .expect("the entry's name")
        );
        assert!(before.contains_key(&entry), "{name}'s entry is stored");
        assert_eq!(
            after.get(&entry),
            before.get(&entry),
            "{name}'s entry is kept"
        );
    }
}

/// An identity intents entry this build cannot attribute to an identity (its
/// envelope is of a format this build does not read) refuses the mob's open,
/// as an entry of any other group does: no read could report it, so a name it
/// may hold would read free.
///
/// RED: keep such an entry by name, unread, and open (the shape before this
/// fix): the reopen succeeds.
#[tokio::test]
async fn an_unattributable_intents_entry_on_a_host_store_refuses_the_open() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let key = (MobId::from("mob"), AgentIdentity::from("later"));
    // A later build's envelope format, under the name its key hashes to.
    let stored = serde_json::to_vec(&serde_json::json!({
        "v": 99,
        "k": ["mob", "later"],
        "d": {"schema_version": 1},
    }))
    .expect("a later build's entry");
    write_intents(&process, move |identity| {
        identity.unreadable_intents.insert(
            key,
            crate::store::in_memory::RawIntentRow {
                stored,
                created_domain: false,
                detail: "an envelope of a later format".to_string(),
            },
        );
    })
    .await;
    drop(process);

    let dyn_host: Arc<dyn HostStore> = Arc::clone(&host) as Arc<dyn HostStore>;
    let realm = SpiRealm::open(dyn_host, SpiRealmConfig::default())
        .await
        .expect("open the realm");
    let mobs = SpiMobStoreHost::for_realm(&realm)
        .await
        .expect("claim the mob families");
    assert!(
        matches!(mobs.open("mob").await, Err(MobStoreError::ReadFailed(_))),
        "the open refuses the entry"
    );
}

/// Every rewrite of a host store's identity intents group writes an entry
/// this build cannot decode back untouched: after another identity's row
/// changes and the store reopens, the entry's bytes are the ones the later
/// build wrote.
#[tokio::test]
async fn a_group_rewrite_keeps_an_undecodable_row_byte_identical() {
    use crate::identity::CreatedIdentityPresence;

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let later_key = (MobId::from("mob"), AgentIdentity::from("later"));
    let later_entry = encode_keyed(
        &later_key,
        &serde_json::json!({"schema_version": 3, "a_later_field": true}),
    )
    .expect("a later build's entry");
    let name = hashed_name(G_INTENT, &later_key).expect("the entry's name");
    let stored = later_entry.to_vec();
    write_intents(&process, move |identity| {
        identity.unreadable_intents.insert(
            later_key,
            crate::store::in_memory::RawIntentRow {
                stored,
                created_domain: true,
                detail: "written by a later build".to_string(),
            },
        );
    })
    .await;
    let process = restart_and_compare(&host, "mob", process).await;
    let entry = |export: &BTreeMap<String, Vec<u8>>| export.get(&format!("mbi:{name}")).cloned();
    assert_eq!(
        entry(&full_export(&process.stores).await),
        Some(later_entry.to_vec()),
        "the reopen keeps the entry as stored"
    );

    // Another identity's row changes: the whole group is rewritten.
    let other = created_record("other", CreatedIdentityPresence::Present);
    write_intents(&process, move |identity| {
        identity
            .created
            .insert((other.mob_id.clone(), other.agent_identity.clone()), other);
    })
    .await;
    let process = restart_and_compare(&host, "mob", process).await;
    assert_eq!(
        entry(&full_export(&process.stores).await),
        Some(later_entry.to_vec()),
        "the rewrite writes the entry back untouched"
    );
}

/// A created entry's row stored under another identity's key reads
/// unreadable for the key it sits under in every reader of a host store, as
/// it does on SQLite: the created identity scan answers it unreadable, so
/// MobMachine reserves the name, and the member binding history answers
/// `IntentUnreadable`, never `CreatedEntry`. The row is written back as it
/// was stored.
///
/// RED: keep the row by its entry's key at import without comparing the
/// record's own mob and identity (the shape before this fix): the binding
/// history answers `CreatedEntry` while the created scan answers
/// `Unreadable`.
#[tokio::test]
async fn a_created_row_under_another_identitys_key_reads_unreadable_on_a_host_store() {
    use crate::identity::{CreatedIdentityObservation, CreatedIdentityPresence};

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let sealed_elsewhere = created_record("sealed-elsewhere", CreatedIdentityPresence::Present);
    write_intents(&process, move |identity| {
        identity.created.insert(
            (MobId::from("mob"), AgentIdentity::from("mismatched")),
            sealed_elsewhere,
        );
    })
    .await;
    let process = restart_and_compare(&host, "mob", process).await;
    let storage = process.stores.storage();
    assert!(matches!(
        created_rows(storage.identity.as_ref())
            .await
            .get(&AgentIdentity::from("mismatched")),
        Some(CreatedIdentityObservation::Unreadable { .. })
    ));
    let history = storage
        .identity_member
        .as_ref()
        .expect("a host store pairs its identities with its members")
        .read_member_binding_journal(&MobId::from("mob"))
        .await
        .expect("the member binding history reads");
    assert_eq!(
        history.intent_rows.get(&AgentIdentity::from("mismatched")),
        Some(&crate::runtime::MemberIdentityManagement::IntentUnreadable)
    );
}

/// Rollback of a host store holding created identities, in-process leg: the
/// decode a published predecessor runs (the whole identity intents group as
/// host-adopted intents, whose records deny unknown fields) fails on a group
/// that holds a created entry's row, so that build does not open the mob's
/// host storage at all. This build reads the group one entry at a time and
/// opens it. A downgrade of a host store is unsupported while a created
/// identity remains on it; the lane-run leg needs the pair's host store
/// adapter.
#[tokio::test]
async fn a_whole_group_decode_refuses_a_host_store_holding_a_created_row() {
    use crate::identity::{CreatedIdentityObservation, CreatedIdentityPresence};

    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let created = created_record("created", CreatedIdentityPresence::Present);
    let row = created.clone();
    write_intents(&process, move |identity| {
        identity
            .created
            .insert((row.mob_id.clone(), row.agent_identity.clone()), row);
    })
    .await;
    let body = process
        .stores
        .bundle
        .identity_image()
        .await
        .expect("the identity image");
    assert!(
        decode_group::<(MobId, AgentIdentity), crate::identity::IdentityIntentRecord>(
            &body, G_INTENT
        )
        .is_err(),
        "a whole-group decode of host-adopted intents refuses the created row"
    );
    let reopened = restart_and_compare(&host, "mob", process).await;
    assert_eq!(
        created_rows(reopened.stores.storage().identity.as_ref())
            .await
            .get(&AgentIdentity::from("created")),
        Some(&CreatedIdentityObservation::Created(created))
    );
}

// ---------------------------------------------------------------------------
// Identity changes: store-owned rows, journal rows and a receipt in one
// transaction, on every built-in store
// ---------------------------------------------------------------------------

/// A store-owned identity's spec with every field set but the backend, the
/// binding and the placement.
fn full_spec(name: &str) -> crate::identity::CreatedIdentitySpec {
    crate::identity::CreatedIdentitySpec::new(name, "worker")
        .with_addressability(crate::identity::IdentityAddressability::InternalOnly)
        .with_display_name(format!("The {name} identity"))
        .with_labels(BTreeMap::from([("team".to_string(), "alpha".to_string())]))
        .with_context(serde_json::json!({"desk": name, "level": 2}))
        .with_additional_instructions(vec![format!("You are {name}.")])
        .with_initial_message(meerkat_core::ContentInput::from(format!("Start, {name}.")))
        .with_runtime_mode_override(crate::MobRuntimeMode::TurnDriven)
}

/// The row a create of `name` writes, as the operation `operation`.
fn spec_row(name: &str, operation: &str) -> crate::identity::CreatedIdentityRecord {
    crate::identity::CreatedIdentityRecord::with_spec(
        MobId::from("mob"),
        full_spec(name),
        1,
        crate::identity::CreatedIdentityPresence::Present,
        crate::identity::CreatedIdentityProvenance::new(operation, 7),
    )
    .expect("a sealed store-owned row")
}

/// The store transaction of a create of `names` as `operation`, under the
/// request digest `digest`: one row and one journal row per identity, and
/// the receipt.
fn create_change(
    operation: &str,
    digest: &str,
    names: &[&str],
) -> crate::store::IdentityChangeWrite {
    crate::store::IdentityChangeWrite {
        receipt: crate::identity::IdentityChangeReceipt::sealed(
            MobId::from("mob"),
            operation,
            digest,
            crate::identity::IdentityChangeKind::Create,
            names
                .iter()
                .map(|name| {
                    crate::identity::IdentityChangeReceiptEntry::new(
                        AgentIdentity::from(*name),
                        crate::identity::IdentityChangeEntryOutcome::Committed,
                    )
                })
                .collect(),
            7,
        )
        .expect("a sealed receipt"),
        rows: names
            .iter()
            .map(|name| crate::store::CreatedIdentityRowWrite {
                record: spec_row(name, operation),
                expected: crate::store::CreatedIdentityRowExpectation::Absent,
            })
            .collect(),
        events: names
            .iter()
            .map(|_| event(MobEventKind::MobCompleted, None))
            .collect(),
    }
}

/// A fresh built-in storage of each kind, by name: in memory, SQLite over a
/// file under `dir`, and a host store over `host` (its process kept beside
/// it).
async fn built_in_storages(
    dir: &std::path::Path,
    host: &Arc<MemoryHost>,
) -> Vec<(&'static str, crate::MobStorage, Option<Process>)> {
    let process = start(host, "mob").await;
    vec![
        ("in memory", crate::MobStorage::in_memory(), None),
        (
            "on SQLite",
            crate::MobStorage::persistent(dir.join("mob.db")).expect("open the SQLite storage"),
            None,
        ),
        ("on a host store", process.stores.storage(), Some(process)),
    ]
}

/// The storage's member store: every built-in storage has one.
fn member_store(storage: &crate::MobStorage) -> &dyn MobIdentityMemberStore {
    storage
        .identity_member
        .as_deref()
        .expect("a built-in storage joins identity rows to its journal")
}

/// The journal's whole length.
async fn journal_len(storage: &crate::MobStorage) -> usize {
    storage
        .events
        .replay_all()
        .await
        .expect("read the journal")
        .len()
}

/// A store-owned identity's row keeps its spec, its revision, its presence
/// and its provenance on every built-in store: read back by the created
/// identity scan and by the row read, from memory, from a SQLite store
/// reopened over its file, and from a host store reopened over its host.
///
/// RED: with the stores' commit of an identity change reverted to the
/// unavailable default, the commit is refused on every store and nothing
/// reads back.
#[tokio::test]
async fn the_v2_row_round_trips_the_spec_on_sqlite_memory_and_host_store() {
    use crate::identity::CreatedIdentityObservation;

    let dir = tempfile::tempdir().expect("a store directory");
    let host = Arc::new(MemoryHost::default());
    let change = create_change("create-pair", "sha256:pair", &["alpha", "beta"]);
    let expected: BTreeMap<AgentIdentity, CreatedIdentityObservation> = change
        .rows
        .iter()
        .map(|row| {
            (
                row.record.agent_identity.clone(),
                CreatedIdentityObservation::Created(row.record.clone()),
            )
        })
        .collect();
    for (name, storage, process) in built_in_storages(dir.path(), &host).await {
        let committed = member_store(&storage)
            .commit_identity_change(&change)
            .await
            .unwrap_or_else(|error| panic!("{name}: the change commits: {error}"));
        assert!(
            matches!(
                committed,
                crate::store::IdentityChangeCommit::Committed { .. }
            ),
            "{name}: {committed:?}"
        );
        // Read back from a reopened store, where the store outlives the
        // process: SQLite's file, and the host store.
        let (storage, _process) = match process {
            Some(process) => {
                drop(storage);
                let reopened = restart_and_compare(&host, "mob", process).await;
                (reopened.stores.storage(), Some(reopened))
            }
            None if name == "on SQLite" => {
                drop(storage);
                (
                    crate::MobStorage::persistent(dir.path().join("mob.db"))
                        .expect("reopen the SQLite storage"),
                    None,
                )
            }
            None => (storage, None),
        };
        assert_eq!(
            created_rows(storage.identity.as_ref()).await,
            expected,
            "{name}"
        );
        for (identity, observation) in &expected {
            assert_eq!(
                member_store(&storage)
                    .observe_created_identity(&MobId::from("mob"), identity)
                    .await
                    .expect("the row read answers")
                    .as_ref(),
                Some(observation),
                "{name}: {identity}"
            );
        }
        let CreatedIdentityObservation::Created(alpha) = &expected[&AgentIdentity::from("alpha")]
        else {
            panic!("alpha's row is a created row");
        };
        assert_eq!(alpha.spec.as_ref(), Some(&full_spec("alpha")), "{name}");
    }
}

/// An identity change's receipt is inserted once: the same operation under
/// the same request digest replays its receipt, the same operation under
/// another digest is refused as a reused id, and neither writes a row, a
/// journal row or a receipt, on every built-in store.
///
/// RED: with the stores' commit reverted to the unavailable default, the
/// first commit is refused on every store.
#[tokio::test]
async fn same_operation_same_digest_replays_and_another_digest_is_operation_reused() {
    let dir = tempfile::tempdir().expect("a store directory");
    let host = Arc::new(MemoryHost::default());
    for (name, storage, _process) in built_in_storages(dir.path(), &host).await {
        let store = member_store(&storage);
        let first = create_change("create-alpha", "sha256:first", &["alpha"]);
        let committed = store
            .commit_identity_change(&first)
            .await
            .unwrap_or_else(|error| panic!("{name}: the first commit: {error}"));
        assert!(
            matches!(
                committed,
                crate::store::IdentityChangeCommit::Committed { .. }
            ),
            "{name}: {committed:?}"
        );
        let journal = journal_len(&storage).await;
        let rows = created_rows(storage.identity.as_ref()).await;

        let replayed = store
            .commit_identity_change(&first)
            .await
            .unwrap_or_else(|error| panic!("{name}: the retry: {error}"));
        assert!(
            matches!(
                &replayed,
                crate::store::IdentityChangeCommit::Replayed { receipt }
                    if *receipt == first.receipt
            ),
            "{name}: {replayed:?}"
        );

        // Another request under the same operation id: another identity, so
        // a row conflict cannot answer for it.
        let reused = store
            .commit_identity_change(&create_change("create-alpha", "sha256:second", &["gamma"]))
            .await
            .unwrap_or_else(|error| panic!("{name}: the reuse: {error}"));
        assert!(
            matches!(
                &reused,
                crate::store::IdentityChangeCommit::OperationReused { receipt }
                    if *receipt == first.receipt
            ),
            "{name}: {reused:?}"
        );
        assert_eq!(
            journal_len(&storage).await,
            journal,
            "{name}: no journal row"
        );
        assert_eq!(
            created_rows(storage.identity.as_ref()).await,
            rows,
            "{name}: no row"
        );
        assert_eq!(
            store
                .observe_identity_change_receipt(&MobId::from("mob"), "create-alpha")
                .await
                .expect("the receipt read answers"),
            Some(first.receipt.clone()),
            "{name}: the receipt is the first commit's"
        );
    }
}

/// One identity change lands whole or not at all on every built-in store:
/// a commit writes its rows, its journal rows and its receipt together; a
/// commit whose expected row differs from the store's (a name a row holds
/// already, the batch's second row) writes none of them, its first row
/// included; and a commit whose journal row the store refuses (a second
/// creation of the mob) writes none of them either.
///
/// RED: with the stores' commit reverted to the unavailable default, the
/// first commit is refused on every store and nothing lands.
#[tokio::test]
async fn a_commit_writes_rows_events_and_receipt_in_one_transaction_on_every_built_in_store() {
    let dir = tempfile::tempdir().expect("a store directory");
    let host = Arc::new(MemoryHost::default());
    for (name, storage, _process) in built_in_storages(dir.path(), &host).await {
        let store = member_store(&storage);
        let before = journal_len(&storage).await;
        let change = create_change("create-alpha", "sha256:alpha", &["alpha"]);
        let committed = store
            .commit_identity_change(&change)
            .await
            .unwrap_or_else(|error| panic!("{name}: the commit: {error}"));
        let crate::store::IdentityChangeCommit::Committed { events } = committed else {
            panic!("{name}: the change commits: {committed:?}");
        };
        assert_eq!(events.len(), 1, "{name}");
        assert_eq!(
            journal_len(&storage).await,
            before + 1,
            "{name}: the journal row"
        );
        assert_eq!(
            created_rows(storage.identity.as_ref()).await.len(),
            1,
            "{name}: the row"
        );
        assert!(
            store
                .observe_identity_change_receipt(&MobId::from("mob"), "create-alpha")
                .await
                .expect("the receipt read")
                .is_some(),
            "{name}: the receipt"
        );

        // A batch of a new name and a taken one, the taken one second:
        // nothing of it lands, the new name's row included.
        let conflicting = create_change("create-batch", "sha256:batch", &["beta", "alpha"]);
        let refused = store
            .commit_identity_change(&conflicting)
            .await
            .unwrap_or_else(|error| panic!("{name}: the conflicting commit: {error}"));
        assert!(
            matches!(
                &refused,
                crate::store::IdentityChangeCommit::RowConflict { identity, current: Some(_) }
                    if identity.as_str() == "alpha"
            ),
            "{name}: {refused:?}"
        );
        assert_eq!(
            journal_len(&storage).await,
            before + 1,
            "{name}: no journal row"
        );
        assert_eq!(
            created_rows(storage.identity.as_ref()).await.len(),
            1,
            "{name}: no row"
        );
        assert_eq!(
            store
                .observe_identity_change_receipt(&MobId::from("mob"), "create-batch")
                .await
                .expect("the receipt read"),
            None,
            "{name}: no receipt"
        );
        assert!(
            !created_rows(storage.identity.as_ref())
                .await
                .contains_key(&AgentIdentity::from("beta")),
            "{name}: the batch's first row did not land"
        );

        // A change whose journal row the store refuses (a second creation of
        // the mob, after its rows were checked): nothing of it lands.
        let mut refused_journal = create_change("create-delta", "sha256:delta", &["delta"]);
        refused_journal.events.push(event(
            MobEventKind::MobCreated {
                definition: Box::new(MobDefinition::explicit("mob")),
            },
            None,
        ));
        let refused = store.commit_identity_change(&refused_journal).await;
        assert!(refused.is_err(), "{name}: {refused:?}");
        assert_eq!(
            journal_len(&storage).await,
            before + 1,
            "{name}: no journal row"
        );
        assert!(
            !created_rows(storage.identity.as_ref())
                .await
                .contains_key(&AgentIdentity::from("delta")),
            "{name}: no row"
        );
        assert_eq!(
            store
                .observe_identity_change_receipt(&MobId::from("mob"), "create-delta")
                .await
                .expect("the receipt read"),
            None,
            "{name}: no receipt"
        );
    }
}

/// A host store whose batch commit fails lands nothing of the change: the
/// commit answers the failure, and a process reopened over the host reads
/// the changes before it only, with no row, journal row or receipt of the
/// failed one.
#[tokio::test]
async fn a_change_whose_host_batch_fails_lands_nothing_on_a_host_store() {
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    let committed = member_store(&storage)
        .commit_identity_change(&create_change("create-alpha", "sha256:alpha", &["alpha"]))
        .await
        .expect("the first change commits");
    assert!(
        matches!(
            committed,
            crate::store::IdentityChangeCommit::Committed { .. }
        ),
        "{committed:?}"
    );
    host.fail_next_commit(HostStoreError::Invalid("refused by the test".to_string()));
    let refused = member_store(&storage)
        .commit_identity_change(&create_change(
            "create-batch",
            "sha256:batch",
            &["beta", "gamma"],
        ))
        .await;
    assert!(refused.is_err(), "{refused:?}");
    drop(storage);
    drop(process);

    let reopened = start(&host, "mob").await;
    let storage = reopened.stores.storage();
    assert_eq!(
        journal_len(&storage).await,
        1,
        "the first change's row only"
    );
    let rows = created_rows(storage.identity.as_ref()).await;
    assert_eq!(
        rows.keys().cloned().collect::<Vec<_>>(),
        vec![AgentIdentity::from("alpha")],
        "the first change's identity only"
    );
    assert_eq!(
        member_store(&storage)
            .observe_identity_change_receipt(&MobId::from("mob"), "create-batch")
            .await
            .expect("the receipt read"),
        None,
        "no receipt"
    );
}

// ---------------------------------------------------------------------------
// The last release's read of a journal entry this build wrote for a record
// ---------------------------------------------------------------------------

/// A frozen copy of the last release's read of the mob scope's journal
/// entries, taken from tag v0.9.19. Nothing in it follows this build: it is
/// the code a host of that release runs over a host store this build wrote.
///
/// From `crates/meerkat-mob/src/store/spi/mod.rs` at the tag: the entry
/// format (line 148) and the event group (line 152); the entry envelope and
/// its format check (`SingleOwned`, lines 288-294; `VersionOnly` and
/// `check_version`, lines 298-312; `decode_single`, lines 344-348); the
/// entry's decode (`StoredEventSchema`, lines 363-367; `decode_event`, lines
/// 372-382); an entry's name (`event_name`, lines 544-546); and the loop of
/// the mob import over the event group (`entries_with_prefix`, lines
/// 401-407; `import_mob`, lines 1653-1671), which the open of a storage runs
/// for its mob scope (`load`, line 1625; `open`, line 2092). The two error
/// classes carry the release's own words (`corrupt`, lines 230-232;
/// `serialization`, lines 234-236; `crates/meerkat-mob/src/store/mod.rs`,
/// lines 494-495 and 600-601).
///
/// From `crates/meerkat-mob/src/event.rs` at the tag, for the last step of
/// the entry's decode (`decode_stored_mob_event`, lines 2455-2858): the
/// stored envelope and its version check (lines 2456-2482; the error they
/// answer, lines 256-258; the version a kind's tag requires, lines
/// 2440-2449; the version itself, line 253) and the decode of the event by
/// the release's types (line 2858; the enum's tagging, lines 469-470, with
/// every variant name it has at the tag and no catch-all).
///
/// Left out, as in this crate's row for the SQLite journal
/// (`tests/released_reader_refuses_new_stored_event_kinds.rs`): the kinds'
/// payloads (each variant is an empty struct variant, which takes any
/// members, because the question is whether the TAG is known), and the
/// replay-only members the release takes out of a kind between the version
/// check and the decode (lines 2483-2857), each for a type tag it names or,
/// for `bridge_member_ref` and `placed_spawn_id`, by name from a kind of any
/// tag: the entries of the row below hold neither. Of the event's members
/// beside the kind (lines 29-38) the copy reads the cursor, which the import
/// compares with the entry's name; the time and the mob are not read.
///
/// To redo the frozen list from git objects (it prints the 67 names below,
/// in the enum's order):
///
/// ```text
/// git show v0.9.19:crates/meerkat-mob/src/event.rs | sed -n '470,1064p' \
///     | grep -oE '^    [A-Z][A-Za-z0-9]*'
/// ```
mod released_host_store_reader {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use serde::Deserialize;
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    const ENTRY_FORMAT: u32 = 1;
    const G_EVENT: &str = "ev";
    const CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION: u32 = 9;
    /// `meerkat-core`, `session/operator_instructions.rs:53` at the tag.
    const OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION: u32 = 10;
    /// `crates/meerkat-mob/src/operator_instruction.rs:357-360` at the tag.
    const OPERATOR_INSTRUCTION_EVENT_TYPES: [&str; 2] = [
        "operator_instruction_committed",
        "member_instruction_targets_recorded",
    ];

    /// The release's `MobEventKind`, as far as its decoding rule for the
    /// type tag goes: the same tagging, the same variant names, no catch-all.
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub(super) enum ReleasedMobEventKind {
        MobCreated {},
        MobDefinitionUpdated {},
        MobOwnerBridgeSessionBound {},
        MobCompleted {},
        MobDestroying {},
        MobDestroyStorageFinalizing {},
        MobReset {},
        MemberSpawned {},
        MemberRetirementStarted {},
        RemoteMemberRuntimeRetired {},
        RemoteMemberSupervisorRevoked {},
        MemberRetired {},
        RespawnTopologyAbandoned {},
        MemberReset {},
        MemberSessionBindingRecovered {},
        ForkJobTerminal {},
        MemberKickoffUpdated {},
        ObjectiveOwnerBound {},
        ObjectiveConcluded {},
        OperatorInstructionCommitted {},
        MemberInstructionTargetsRecorded {},
        MembersWired {},
        MembersWiredBatch {},
        MembersUnwired {},
        ExternalPeerWired {},
        ExternalPeerUnwired {},
        FlowStarted {},
        FlowCompleted {},
        FlowFailed {},
        FlowCanceled {},
        StepDispatched {},
        StepTargetCompleted {},
        StepTargetFailed {},
        RemoteTurnObligationRecorded {},
        RemoteTurnOutcomeResolved {},
        RemoteTurnOutcomeAcknowledged {},
        RemoteTurnOutcomeDisposed {},
        PlacedCompletionLifecycleQuiesceStarted {},
        MobStopped {},
        PlacedCompletionLifecycleQuiesceEnded {},
        PlacedCompletionObligationRecorded {},
        PlacedCompletionCancellationRequested {},
        PlacedCompletionOutcomeResolved {},
        PlacedCompletionOutcomeClosed {},
        PlacedCompletionOutcomeAcknowledged {},
        PlacedCompletionOutcomeDisposed {},
        PlacedKickoffObligationRecorded {},
        PlacedKickoffOutcomeResolved {},
        PlacedKickoffRejectedNoEffect {},
        PlacedKickoffOutcomeAcknowledged {},
        PlacedKickoffOutcomeDisposed {},
        RemoteMemberReleaseConfirmed {},
        RemoteHostBindStarted {},
        RemoteHostBindConfirmed {},
        RemoteHostBindCompleted {},
        RemoteHostBindAbortedNoEffect {},
        RemoteHostRevokeStarted {},
        RemoteHostRevokeConfirmed {},
        RemoteHostRevokeCompleted {},
        StepCompleted {},
        StepFailed {},
        StepSkipped {},
        TopologyViolation {},
        SupervisorEscalation {},
        SupervisorEscalationFailed {},
        OrchestratorResumeNotificationFailed {},
        OperatorActionRecorded {},
    }

    /// The release's `MobEvent`, as far as the copy reads it.
    #[derive(Debug, Deserialize, PartialEq)]
    pub(super) struct ReleasedMobEvent {
        pub(super) cursor: u64,
        pub(super) kind: ReleasedMobEventKind,
    }

    /// The release's `MobStoreError`, the two classes this read answers.
    #[derive(Debug, PartialEq)]
    pub(super) enum Refusal {
        Serialization(String),
        ReadFailed(String),
    }

    impl std::fmt::Display for Refusal {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Serialization(text) => write!(f, "Serialization error: {text}"),
                Self::ReadFailed(text) => write!(f, "Read failed: {text}"),
            }
        }
    }

    fn corrupt(detail: impl std::fmt::Display) -> Refusal {
        Refusal::ReadFailed(format!("host store mob data is invalid: {detail}"))
    }

    fn serialization(error: serde_json::Error) -> Refusal {
        Refusal::Serialization(error.to_string())
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SingleOwned<V> {
        #[allow(dead_code)]
        v: u32,
        d: V,
    }

    #[derive(Deserialize)]
    struct VersionOnly {
        v: u32,
    }

    fn check_version(bytes: &[u8]) -> Result<(), Refusal> {
        let version: VersionOnly = serde_json::from_slice(bytes).map_err(serialization)?;
        if version.v != ENTRY_FORMAT {
            return Err(corrupt(format!(
                "entry format {} is not supported (this build reads {ENTRY_FORMAT})",
                version.v
            )));
        }
        Ok(())
    }

    fn decode_single<V: DeserializeOwned>(bytes: &[u8]) -> Result<V, Refusal> {
        check_version(bytes)?;
        let entry: SingleOwned<V> = serde_json::from_slice(bytes).map_err(serialization)?;
        Ok(entry.d)
    }

    #[derive(Deserialize)]
    struct StoredEventSchema {
        #[serde(default)]
        schema_version: Option<Value>,
    }

    fn stored_mob_event_format_error(message: impl Into<String>) -> serde_json::Error {
        serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            message.into(),
        ))
    }

    fn stored_mob_event_schema_version_for_type(kind_type: Option<&str>) -> u32 {
        match kind_type {
            Some(kind_type) if OPERATOR_INSTRUCTION_EVENT_TYPES.contains(&kind_type) => {
                OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION
            }
            _ => CURRENT_STORED_MOB_EVENT_SCHEMA_VERSION,
        }
    }

    fn decode_stored_mob_event(bytes: &[u8]) -> Result<ReleasedMobEvent, serde_json::Error> {
        let mut encoded: Value = serde_json::from_slice(bytes)?;
        let encoded_object = encoded.as_object_mut().ok_or_else(|| {
            stored_mob_event_format_error("stored mob event envelope must be an object")
        })?;
        let schema_version = encoded_object
            .remove("schema_version")
            .and_then(|value| value.as_u64())
            .ok_or_else(|| {
                stored_mob_event_format_error(
                    "stored mob event missing schema_version; pre-0.6 mob event history is unsupported",
                )
            })?;
        let expected_schema_version = stored_mob_event_schema_version_for_type(
            encoded_object
                .get("event")
                .and_then(|event| event.get("kind"))
                .and_then(|kind| kind.get("type"))
                .and_then(Value::as_str),
        );
        if schema_version != u64::from(expected_schema_version) {
            return Err(stored_mob_event_format_error(format!(
                "unsupported stored mob event schema_version={schema_version}; expected {expected_schema_version}",
            )));
        }
        let value = encoded_object.remove("event").ok_or_else(|| {
            stored_mob_event_format_error("stored mob event missing event payload")
        })?;
        // Lines 2483-2857 at the tag are left out here (see the module's
        // words): they take replay-only members out of kinds whose tag the
        // release knows.
        serde_json::from_value(value)
    }

    /// The release's decode of the event entry `name`.
    pub(super) fn decode_event(name: &str, bytes: &[u8]) -> Result<ReleasedMobEvent, Refusal> {
        let stored: Box<serde_json::value::RawValue> = decode_single(bytes)?;
        let schema: StoredEventSchema =
            serde_json::from_str(stored.get()).map_err(serialization)?;
        if schema.schema_version.is_none() {
            return Err(Refusal::ReadFailed(format!(
                "host store mob event {name} was written by a pre-release 0.9.5 build in a form \
                 this release does not read: recreate the mob"
            )));
        }
        decode_stored_mob_event(stored.get().as_bytes()).map_err(serialization)
    }

    pub(super) fn event_name(cursor: u64) -> String {
        format!("{G_EVENT}/{cursor:020}")
    }

    /// The loop of the release's mob import over the event group of a loaded
    /// body. It answers the events only when it read every entry: the release
    /// assigns them to its memory after the loop (lines 1680-1685), and the
    /// first entry it refuses fails the import, the load and the open.
    pub(super) fn import_events(
        body: &BTreeMap<String, Arc<Vec<u8>>>,
    ) -> Result<Vec<ReleasedMobEvent>, Refusal> {
        let mut events: Vec<ReleasedMobEvent> = Vec::new();
        let prefix = format!("{G_EVENT}/");
        for (name, bytes) in body
            .range(prefix.clone()..)
            .take_while(|(name, _)| name.starts_with(&prefix))
        {
            let event = decode_event(name, bytes)?;
            if event_name(event.cursor) != *name {
                return Err(corrupt(format!(
                    "event entry {name} holds cursor {}",
                    event.cursor
                )));
            }
            if events
                .last()
                .is_some_and(|last| last.cursor >= event.cursor)
            {
                return Err(corrupt("event cursors do not increase"));
            }
            events.push(event);
        }
        Ok(events)
    }
}

/// What the host answers a load of the storage's mob scope: its entries by
/// name, read from the host as the load reads them before the mob import.
async fn mob_scope_body_from_the_host(stores: &SpiMobStores) -> BTreeMap<String, EntryBytes> {
    let bundle = &stores.bundle;
    let mut guards = bundle.realm.lock_scopes(&bundle.all_scope_ids()).await;
    let mut out = BTreeMap::new();
    for guard in &mut guards {
        if guard.id().family.tag != MOB_FAMILY.tag {
            continue;
        }
        bundle.realm.check_scope(guard).expect("the scope serves");
        out.extend(
            bundle
                .realm
                .load_body(guard)
                .await
                .expect("the scope's body"),
        );
        out.extend(
            bundle
                .realm
                .pinned_values(guard)
                .await
                .expect("the scope's pinned values"),
        );
    }
    out
}

/// Everything the in-test host holds: every scope with its version, its
/// commit, its head, its row window and its rows, and the number of batches
/// the host committed.
fn host_holdings(host: &MemoryHost) -> (String, usize) {
    let state = host.state();
    (format!("{:?}", state.scopes), state.batches.len())
}

/// A host of the last release over a host store whose journal holds a
/// host's record: the open of that storage reads the mob scope's event group
/// entry by entry and fails at the first entry it cannot decode. It skips no
/// entry, so that storage is refused whole, as a SQLite journal with such a
/// row is.
///
/// The read is a frozen copy of that release's code
/// ([`released_host_store_reader`]); the entries are the ones this build's
/// host store committed for an event, the record and an event, read back
/// from the host as a load reads them. The copy reads the first entry,
/// refuses the record's with the release's words and never reaches the
/// third. The read writes nothing: the host holds the same scopes, heads and
/// rows after it, this build still reads the record and the journal's last
/// cursor, and a reopen loads the same entries.
///
/// What stands in: the release's read is a copy of its source, not its
/// binary, and the host is the in-test one. What a host of the last release
/// does with a storage whose open failed is not part of this row.
#[tokio::test]
async fn the_last_releases_reader_refuses_a_host_store_entry_written_for_a_host_record() {
    use released_host_store_reader as released;

    let cursors = |events: &[MobEvent]| events.iter().map(|event| event.cursor).collect::<Vec<_>>();
    let host = Arc::new(MemoryHost::default());
    let process = start(&host, "mob").await;
    let storage = process.stores.storage();
    storage
        .events
        .append(event(MobEventKind::MobCompleted, None))
        .await
        .expect("append");
    let record = storage
        .events
        .append_record(crate::event::NewMobJournalRecord {
            mob_id: MobId::from("mob"),
            timestamp: Some(
                "2026-01-02T03:04:05Z"
                    .parse::<DateTime<Utc>>()
                    .expect("a time"),
            ),
            kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        })
        .await
        .expect("append the record");
    storage
        .events
        .append(event(MobEventKind::MobStopped, None))
        .await
        .expect("append");
    assert_eq!(record.cursor, 2);
    drop(storage);
    drop(process);

    // Another process opens the storage. What the host answers a load of
    // the mob scope is what a host of the last release would be handed.
    let process = start(&host, "mob").await;
    let found = host_holdings(&host);
    let exported = full_export(&process.stores).await;
    let body = mob_scope_body_from_the_host(&process.stores).await;
    let names = [event_name(1), event_name(2), event_name(3)];
    assert_eq!(
        body.keys()
            .filter(|name| name.starts_with("ev/"))
            .collect::<Vec<_>>(),
        names.iter().collect::<Vec<_>>(),
        "the event group holds the two events and the record, each under its cursor"
    );
    assert_eq!(
        names,
        [
            released::event_name(1),
            released::event_name(2),
            released::event_name(3)
        ],
        "the last release names an entry the same way"
    );
    let entry = &body[&names[1]];
    let entry_text = std::str::from_utf8(entry).expect("the entry is text");
    assert_eq!(
        entry_text,
        r#"{"v":1,"d":{"event":{"cursor":2,"kind":{"type":"mob_owner_archive_cleanup_cleared"},"mob_id":"mob","timestamp":"2026-01-02T03:04:05Z"},"schema_version":9}}"#,
        "the entry this build's host store commits for the record"
    );

    // The copy is no blanket refusal: it reads the events' entries.
    assert_eq!(
        released::decode_event(&names[0], &body[&names[0]]),
        Ok(released::ReleasedMobEvent {
            cursor: 1,
            kind: released::ReleasedMobEventKind::MobCompleted {},
        })
    );
    assert_eq!(
        released::decode_event(&names[2], &body[&names[2]]),
        Ok(released::ReleasedMobEvent {
            cursor: 3,
            kind: released::ReleasedMobEventKind::MobStopped {},
        })
    );

    // The record's entry is refused, and the import of the scope with it.
    let refused = released::decode_event(&names[1], entry)
        .expect_err("the last release does not read the record's entry");
    let import = released::import_events(&body)
        .expect_err("the last release's import of the mob scope fails");
    assert_eq!(
        import, refused,
        "the import fails with the refusal of the record's entry"
    );
    let released::Refusal::Serialization(text) = &refused else {
        panic!("the decode of the kind refuses the entry: {refused:?}");
    };
    let (unknown, known) = text
        .split_once(", expected one of ")
        .unwrap_or_else(|| panic!("serde names the kinds it knows: {text}"));
    assert_eq!(
        unknown,
        "unknown variant `mob_owner_archive_cleanup_cleared`"
    );
    assert_eq!(
        known.split(", ").count(),
        67,
        "the kinds of the last release: {known}"
    );

    // Nothing of the store is rewritten or dropped by the read.
    assert_eq!(
        host_holdings(&host),
        found,
        "the host holds what it held before the read"
    );
    assert_eq!(
        mob_scope_body_from_the_host(&process.stores).await,
        body,
        "the host answers the same entries"
    );
    assert_eq!(full_export(&process.stores).await, exported);
    let storage = process.stores.storage();
    let journal = storage.events.replay_journal().await.expect("the journal");
    assert_eq!(journal.records, vec![record]);
    assert_eq!(cursors(&journal.events), vec![1, 3]);
    assert_eq!(storage.events.latest_cursor().await.expect("latest"), 3);
    drop(storage);
    let process = restart_and_compare(&host, "mob", process).await;
    assert_eq!(
        mob_scope_body_from_the_host(&process.stores).await,
        body,
        "a reopen is answered the same entries"
    );
    assert_eq!(
        process
            .stores
            .storage()
            .events
            .latest_cursor()
            .await
            .expect("latest"),
        3
    );

    println!(
        "host store entry {} as this build committed it for the record: {entry_text}",
        names[1]
    );
    println!(
        "the last release's read of the event group: {}: read, cursor 1; {}: REFUSED: {}, \
         expected one of (its 67 kinds); {}: not reached, the import of the mob scope and \
         the open of the storage fail with that refusal",
        names[0],
        names[1],
        refused
            .to_string()
            .split(", expected one of ")
            .next()
            .unwrap_or_default(),
        names[2],
    );
    println!(
        "after the read: the host holds what it held (scopes: {}; batches committed: {}, \
         none added); this build reads events at cursors {:?}, the record at cursor {}, \
         latest cursor 3; a reopen is answered the same {} entries of the mob scope",
        host.state().scopes.len(),
        found.1,
        cursors(&journal.events),
        journal.records[0].cursor,
        body.len(),
    );
}

// A scope is handed, when it is let go, to the call that queued for it, and
// that call's task is woken where the scope was let go. Let go by a task on
// a worker of a multi-thread runtime, the task is woken on that worker and
// no other worker takes it. A write lets its scopes go through the realm's
// hand-over record, which lets a scope with a call queued go on a thread of
// the store's own. The rows ask the same of a read: a read of the storage
// that ends in a task which then holds its worker leaves the mob scope to
// the read queued behind it, and a read made on another thread is served.
// The control's task gives its worker up instead.
mod a_read_lets_its_scopes_go_as_a_write_does {
    use super::*;

    /// How long the read made on the thread outside may take.
    const BOUND: Duration = Duration::from_secs(5);

    /// How the row's task waits for the thread outside once its read ended.
    #[derive(Clone, Copy)]
    enum Wait {
        /// In place, holding its worker: what a synchronous wait does.
        InPlace,
        /// Giving its worker up between looks: the control.
        Yielding,
    }

    /// What the thread outside the row's runtime saw.
    struct Outside {
        /// Whether its read answered within [`BOUND`].
        served: bool,
        /// Whether a task it spawned on the row's runtime, right before its
        /// read, ran within [`BOUND`]: the runtime had a worker to spare.
        spare_worker_ran: bool,
    }

    fn read_row(wait: Wait) -> Outside {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the row's runtime");
        let row_runtime = runtime.handle().clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
        runtime.spawn(async move {
            let host = Arc::new(MemoryHost::default());
            let process = start(&host, "mob").await;
            let storage = process.stores.storage();

            // A thread of no runtime of the row's. On the signal it spawns
            // a task on the row's runtime, to see whether a worker is free,
            // reads the storage on a runtime of its own, and reports.
            let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
            let (report_tx, report_rx) = std::sync::mpsc::channel::<Outside>();
            std::thread::spawn({
                let events = Arc::clone(&storage.events);
                move || {
                    let own = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("the outside thread's runtime");
                    if go_rx.recv().is_err() {
                        return;
                    }
                    let (ran_tx, ran_rx) = std::sync::mpsc::channel::<()>();
                    row_runtime.spawn(async move {
                        let _ = ran_tx.send(());
                    });
                    let served = own.block_on(async {
                        matches!(
                            tokio::time::timeout(BOUND, events.latest_cursor()).await,
                            Ok(Ok(_))
                        )
                    });
                    let spare_worker_ran = ran_rx.recv_timeout(BOUND).is_ok();
                    let _ = report_tx.send(Outside {
                        served,
                        spare_worker_ran,
                    });
                }
            });

            // From a poll of its own, whatever the setup above did: a worker
            // stops using its LIFO slot after a few tasks in a row from it,
            // and a task that yields is polled next from the run queue.
            tokio::task::yield_now().await;

            // This task's own read of the storage, kept inside by the lock
            // of the in-memory log: it has the mob scope and waits there.
            let in_memory = process.stores.bundle.events.aggregate.write().await;
            let mut own_read = Box::pin(storage.events.replay_all());
            let inside = tokio::select! {
                biased;
                _ = &mut own_read => false,
                () = std::future::ready(()) => true,
            };
            assert!(
                inside,
                "the own read answered while the in-memory log was locked"
            );

            // A read from another task of this runtime. It says that it
            // started and, in the same poll, queues for the mob scope: when
            // this task runs again, the read is queued.
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let _queued = tokio::spawn({
                let events = Arc::clone(&storage.events);
                async move {
                    let _ = started_tx.send(());
                    events.latest_cursor().await.map(|_| ())
                }
            });
            started_rx.await.expect("the queued read starts");

            // The own read ends, and this task goes on to its wait without
            // yielding in between.
            drop(in_memory);
            let ended = tokio::select! {
                biased;
                read = &mut own_read => Some(read),
                () = std::future::ready(()) => None,
            };
            ended
                .expect("the own read ends at once when the in-memory log is free")
                .expect("the own read answers");
            let _ = go_tx.send(());
            let outside = match wait {
                Wait::InPlace => report_rx
                    .recv_timeout(BOUND * 3)
                    .expect("the thread outside reports"),
                Wait::Yielding => loop {
                    match report_rx.try_recv() {
                        Ok(outside) => break outside,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            panic!("the thread outside ended without a report")
                        }
                    }
                },
            };
            let _ = done_tx.send(outside);
        });
        let outside = done_rx.recv_timeout(BOUND * 4);
        runtime.shutdown_background();
        outside.expect("the row's task reports")
    }

    fn assert_served(outside: &Outside) {
        assert!(
            outside.spare_worker_ran,
            "the row's runtime had no worker to spare: the row shows nothing"
        );
        assert!(
            outside.served,
            "a read of the storage made on another thread was not served within {BOUND:?} while \
             the worker whose task ended a read of it waited; the runtime's other worker was idle"
        );
    }

    #[test]
    fn a_read_ended_by_a_task_that_then_waits_leaves_the_scope_to_a_read_on_another_thread() {
        assert_served(&read_row(Wait::InPlace));
    }

    #[test]
    fn a_read_ended_by_a_task_that_then_yields_leaves_the_scope_to_a_read_on_another_thread() {
        assert_served(&read_row(Wait::Yielding));
    }
}

// The identity write fence of a host store realm holds the storage's
// identity scope while a fenced runtime write runs. It takes the scope's
// cell directly: the fence is synchronous, and answers Backoff when the
// scope is taken. The rows ask of it what the rows above ask of a read: a
// fenced write that ends in a task which then holds its worker leaves the
// identity scope to the call queued behind it, and a read of the identity
// authority made on another thread is served. The control's task gives its
// worker up instead.
#[cfg(feature = "runtime-adapter")]
mod a_fenced_runtime_write_lets_the_identity_scope_go_as_a_write_does {
    use super::*;
    use meerkat_runtime::{
        RuntimeStoreError, RuntimeStoreWriteFence, RuntimeStoreWriteFenceOutcome,
    };

    /// How long the read made on the thread outside may take.
    const BOUND: Duration = Duration::from_secs(5);

    /// How the row's task waits for the thread outside once its fenced
    /// write ended.
    #[derive(Clone, Copy)]
    enum Wait {
        /// In place, holding its worker: what a synchronous wait does.
        InPlace,
        /// Giving its worker up between looks: the control.
        Yielding,
    }

    /// What the thread outside the row's runtime saw.
    struct Outside {
        /// Whether its read answered within [`BOUND`].
        served: bool,
        /// Whether a task it spawned on the row's runtime, right before its
        /// read, ran within [`BOUND`]: the runtime had a worker to spare.
        spare_worker_ran: bool,
    }

    /// The fence the identity fence stands around: it runs the write.
    struct Admit;

    impl RuntimeStoreWriteFence for Admit {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            operation().map(|()| RuntimeStoreWriteFenceOutcome::Applied)
        }
    }

    fn fenced_write_row(wait: Wait) -> Outside {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the row's runtime");
        let row_runtime = runtime.handle().clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<Outside>();
        runtime.spawn(async move {
            let host = Arc::new(MemoryHost::default());
            let process = start(&host, "mob").await;
            let storage = process.stores.storage();
            let bundle = &process.stores.bundle;
            let fence = stores::SpiIdentityRuntimeWriteFence::over(bundle, Arc::new(Admit));
            let identity_cell = bundle.realm.cell(&bundle.identity_scope);
            let mob_id = MobId::from("mob");
            let absent = AgentIdentity::from("absent");

            // A thread of no runtime of the row's. On the signal it spawns
            // a task on the row's runtime, to see whether a worker is free,
            // reads the identity authority on a runtime of its own, and
            // reports.
            let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
            let (report_tx, report_rx) = std::sync::mpsc::channel::<Outside>();
            std::thread::spawn({
                let identity = Arc::clone(&storage.identity);
                let mob_id = mob_id.clone();
                let absent = absent.clone();
                move || {
                    let own = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("the outside thread's runtime");
                    if go_rx.recv().is_err() {
                        return;
                    }
                    let (ran_tx, ran_rx) = std::sync::mpsc::channel::<()>();
                    row_runtime.spawn(async move {
                        let _ = ran_tx.send(());
                    });
                    let served = own.block_on(async {
                        matches!(
                            tokio::time::timeout(
                                BOUND,
                                identity.observe_identity_intent(&mob_id, &absent)
                            )
                            .await,
                            Ok(Ok(_))
                        )
                    });
                    let spare_worker_ran = ran_rx.recv_timeout(BOUND).is_ok();
                    let _ = report_tx.send(Outside {
                        served,
                        spare_worker_ran,
                    });
                }
            });

            // A read of the identity authority from another task of this
            // runtime. It waits to be told that the fenced write has the
            // identity scope, says that it starts and, in the same poll,
            // queues for that scope.
            let (parked_tx, parked_rx) = tokio::sync::oneshot::channel::<()>();
            let (held_tx, held_rx) = tokio::sync::oneshot::channel::<()>();
            let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
            let _queued = tokio::spawn({
                let identity = Arc::clone(&storage.identity);
                let mob_id = mob_id.clone();
                let absent = absent.clone();
                async move {
                    let _ = parked_tx.send(());
                    if held_rx.await.is_err() {
                        return;
                    }
                    let _ = started_tx.send(());
                    let _ = identity.observe_identity_intent(&mob_id, &absent).await;
                }
            });
            // The read's task has run once and waits: a task that was only
            // spawned would stay with this task's worker while the fenced
            // write holds that worker.
            parked_rx.await.expect("the read's task runs");
            // It is told from a thread of no runtime, so that the worker
            // this task does not hold takes it.
            let (tell_tx, tell_rx) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || {
                if tell_rx.recv().is_ok() {
                    let _ = held_tx.send(());
                }
            });

            // From a poll of its own, whatever the setup above did: a worker
            // stops using its LIFO slot after a few tasks in a row from it,
            // and a task that yields is polled next from the run queue.
            tokio::task::yield_now().await;

            // The fenced write. It runs under the identity scope's lock and
            // stays there until the read has queued for that scope.
            let outcome = fence.execute_if_current(Box::new(|| {
                let holders = Arc::strong_count(&identity_cell);
                let _ = tell_tx.send(());
                started_rx
                    .recv_timeout(BOUND)
                    .expect("the read starts while the fenced write runs");
                // The read holds the scope's cell from the moment it asks
                // the realm for it, an instant before it joins the queue.
                let asked_by = std::time::Instant::now() + BOUND;
                while Arc::strong_count(&identity_cell) <= holders {
                    assert!(
                        std::time::Instant::now() < asked_by,
                        "the read did not ask for the identity scope"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(50));
                Ok(())
            }));
            assert!(
                matches!(outcome, Ok(RuntimeStoreWriteFenceOutcome::Applied)),
                "the fenced write ran"
            );

            // The fenced write ended, and this task goes on to its wait
            // without yielding in between.
            let _ = go_tx.send(());
            let outside = match wait {
                Wait::InPlace => report_rx
                    .recv_timeout(BOUND * 3)
                    .expect("the thread outside reports"),
                Wait::Yielding => loop {
                    match report_rx.try_recv() {
                        Ok(outside) => break outside,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                            panic!("the thread outside ended without a report")
                        }
                    }
                },
            };
            let _ = done_tx.send(outside);
        });
        let outside = done_rx.recv_timeout(BOUND * 4);
        runtime.shutdown_background();
        outside.expect("the row's task reports")
    }

    fn assert_served(outside: &Outside) {
        assert!(
            outside.spare_worker_ran,
            "the row's runtime had no worker to spare: the row shows nothing"
        );
        assert!(
            outside.served,
            "a read of the identity authority made on another thread was not served within \
             {BOUND:?} while the worker whose task ended a fenced write waited; the runtime's \
             other worker was idle"
        );
    }

    #[test]
    fn a_fenced_write_ended_by_a_task_that_then_waits_leaves_the_scope_to_a_read_elsewhere() {
        assert_served(&fenced_write_row(Wait::InPlace));
    }

    #[test]
    fn a_fenced_write_ended_by_a_task_that_then_yields_leaves_the_scope_to_a_read_elsewhere() {
        assert_served(&fenced_write_row(Wait::Yielding));
    }
}
