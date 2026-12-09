//! Actual lifecycle capture and cold reload across SQLite and host-SPI process cuts.
//!
//! Finite routing is process-local. These tests do not introduce a State codec:
//! the disk fixture below stores only the bytes the production SPI acknowledges.
//! Added finite fields in those bytes are malformed wire data, not a decoded
//! full-State invariant violation. The public full-State refusal is tested
//! separately before a driver can hold the candidate.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
use super::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
struct ScopeImage {
    kind: ScopeKind,
    name: String,
    version: ScopeVersion,
    commit_id: CommitId,
    head: Vec<u8>,
    start: u64,
    rows: BTreeMap<u64, Vec<u8>>,
    end: u64,
}
#[derive(Serialize, Deserialize)]
struct DiskImage {
    adapter_version: u32,
    token: u64,
    lease_until_unix_ms: Option<u64>,
    scopes: Vec<ScopeImage>,
    deleted: Vec<(ScopeKind, String)>,
    landed: Vec<String>,
    commits: u64,
}
fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn io_error(error: impl std::fmt::Display) -> HostStoreError {
    HostStoreError::Unavailable(format!("finite persistence test host: {error}"))
}

pub(crate) struct DiskHost {
    inner: TestHost,
    path: PathBuf,
    gate: tokio::sync::Mutex<()>,
}
impl DiskHost {
    pub(crate) fn open(path: &Path) -> Self {
        let inner = TestHost::new();
        if path.exists() {
            let image: DiskImage = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!(image.adapter_version, 1);
            let mut state = inner.state();
            state.token = image.token;
            state.lease_until = image.lease_until_unix_ms.and_then(|end| {
                end.checked_sub(unix_ms())
                    .map(|remaining| Instant::now() + Duration::from_millis(remaining))
            });
            state.scopes = image
                .scopes
                .into_iter()
                .map(|s| {
                    (
                        (s.kind, s.name),
                        StoredScope {
                            version: s.version,
                            commit_id: s.commit_id,
                            head: s.head,
                            start: s.start,
                            rows: s.rows,
                            end: s.end,
                        },
                    )
                })
                .collect();
            state.deleted = image.deleted.into_iter().collect();
            state.landed = image.landed.into_iter().collect();
            state.commits = image.commits;
        }
        Self {
            inner,
            path: path.to_owned(),
            gate: tokio::sync::Mutex::new(()),
        }
    }
    fn persist(&self) -> Result<(), HostStoreError> {
        let state = self.inner.state();
        assert!(
            state.conflicts.is_empty(),
            "no host conflict injection in this fixture"
        );
        let image = DiskImage {
            adapter_version: 1,
            token: state.token,
            lease_until_unix_ms: state.lease_until.map(|end| {
                unix_ms() + end.saturating_duration_since(Instant::now()).as_millis() as u64
            }),
            scopes: state
                .scopes
                .iter()
                .map(|((kind, name), s)| ScopeImage {
                    kind: *kind,
                    name: name.clone(),
                    version: s.version,
                    commit_id: s.commit_id.clone(),
                    head: s.head.clone(),
                    start: s.start,
                    rows: s.rows.clone(),
                    end: s.end,
                })
                .collect(),
            deleted: state.deleted.iter().cloned().collect(),
            landed: state.landed.iter().cloned().collect(),
            commits: state.commits,
        };
        drop(state);
        let bytes = serde_json::to_vec_pretty(&image).map_err(io_error)?;
        let temp = self.path.with_extension("pending");
        {
            use std::io::Write;
            let mut file = std::fs::File::create(&temp).map_err(io_error)?;
            file.write_all(&bytes).map_err(io_error)?;
            file.sync_all().map_err(io_error)?;
        }
        std::fs::rename(&temp, &self.path).map_err(io_error)?;
        std::fs::File::open(self.path.parent().unwrap())
            .map_err(io_error)?
            .sync_all()
            .map_err(io_error)?;
        Ok(())
    }
}
#[async_trait]
impl HostStore for DiskHost {
    async fn acquire_fence(&self, mode: AcquireMode) -> Result<FenceGrant, HostStoreError> {
        let _guard = self.gate.lock().await;
        let grant = self.inner.acquire_fence(mode).await?;
        self.persist()?;
        Ok(grant)
    }
    async fn renew_fence(&self, token: FenceToken) -> Result<(), HostStoreError> {
        let _guard = self.gate.lock().await;
        self.inner.renew_fence(token).await?;
        self.persist()
    }
    fn fence_timing(&self) -> FenceTiming {
        self.inner.fence_timing()
    }
    async fn load_head(&self, scope: &ScopeRef) -> Result<Option<VersionedHead>, HostStoreError> {
        let _guard = self.gate.lock().await;
        self.inner.load_head(scope).await
    }
    async fn list_heads(
        &self,
        kind: ScopeKind,
        after: Option<&ScopeName>,
        limit: usize,
    ) -> Result<HeadPage, HostStoreError> {
        let _guard = self.gate.lock().await;
        self.inner.list_heads(kind, after, limit).await
    }
    async fn read_rows(
        &self,
        scope: &ScopeRef,
        from: RowIndex,
        limit: usize,
    ) -> Result<Vec<Row>, HostStoreError> {
        let _guard = self.gate.lock().await;
        self.inner.read_rows(scope, from, limit).await
    }
    async fn commit(&self, batch: &CommitBatch) -> Result<(), HostStoreError> {
        let _guard = self.gate.lock().await;
        self.inner.commit(batch).await?;
        self.persist()
    }
}

use super::super::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};
use crate::RuntimeDriverError;
use crate::driver::PersistentRuntimeDriver;
use crate::identifiers::LogicalRuntimeId;
use crate::meerkat_machine::{driver::reconcile_runtime_authority_for_cold_recovery, dsl};
use crate::store::{MachineLifecycleObservation, RuntimeStore};

const FIELDS: [&str; 4] = [
    "model_routing_pending_switch_request_id",
    "model_routing_pending_switch_turns",
    "model_routing_turn_override_id",
    "model_routing_turn_remaining_turns",
];
const WORKER: &str =
    "store::spi::test_host::finite_routing_persistence::finite_persistence_process_worker";

#[derive(Debug, Serialize, Deserialize)]
struct Case {
    runtime: String,
    kind: String,
    remaining: u64,
}

fn apply(driver: &mut PersistentRuntimeDriver, input: dsl::MeerkatMachineInput) {
    let shared = driver.inner_ref().shared_dsl_authority();
    let mut authority = shared.lock().unwrap();
    dsl::MeerkatMachineMutator::apply(&mut *authority, input)
        .expect("reachable routing transition");
}

fn finite_request(turns: u64) -> dsl::MeerkatMachineInput {
    dsl::MeerkatMachineInput::RequestFiniteSwitchTurn {
        request_id: "finite".into(),
        target_model: "finite-target".into(),
        turns,
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(dsl::TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    }
}

fn until_changed_request() -> dsl::MeerkatMachineInput {
    dsl::MeerkatMachineInput::RequestUntilChangedSwitchTurn {
        request_id: "persistent".into(),
        target_model: "persistent-target".into(),
        target_realtime_capable: false,
        requires_approval: false,
        approval_available: false,
        approval_denied: false,
        approval_reason: None,
        realtime_detach_allowed: false,
        target_carries_transcript: true,
        target_reasoning_effort: Some(dsl::TargetReasoningEffortVerdict::NoHeldEffort),
        inspected_current_identity: None,
    }
}

async fn open_store(root: &Path, carrier: &str) -> Arc<dyn RuntimeStore> {
    match carrier {
        "sqlite" => {
            Arc::new(crate::store::SqliteRuntimeStore::new(root.join("runtime.sqlite3")).unwrap())
        }
        "spi" => {
            let host = Arc::new(DiskHost::open(&root.join("host.json")));
            let realm = SpiRealm::open(
                host,
                SpiRealmConfig {
                    acquire: AcquireMode::Takeover,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            Arc::new(SpiRuntimeStore::open(realm).await.unwrap())
        }
        _ => panic!("unknown carrier"),
    }
}

async fn write_cases(root: &Path, carrier: &str) {
    let store = open_store(root, carrier).await;
    let mut cases = Vec::new();
    for kind in ["pending", "active", "coexisting"] {
        for remaining in [1, 2] {
            let session = meerkat_core::SessionId::new();
            let runtime = LogicalRuntimeId::for_session(&session);
            let mut driver = PersistentRuntimeDriver::new(
                runtime.clone(),
                Arc::clone(&store),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            );
            driver
                .inner_mut()
                .install_registered_authority_for_test(
                    dsl::SessionId::from_domain(&session),
                    None,
                    None,
                    None,
                    None,
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                )
                .unwrap();
            apply(
                &mut driver,
                dsl::MeerkatMachineInput::SetModelRoutingBaseline {
                    baseline_model: "baseline".into(),
                    realtime_capable: false,
                },
            );
            apply(&mut driver, finite_request(remaining));
            if kind != "pending" {
                apply(
                    &mut driver,
                    dsl::MeerkatMachineInput::AdmitModelRoutingAssistantTurn,
                );
            }
            if kind == "coexisting" {
                apply(&mut driver, until_changed_request());
            }
            let shared = driver.inner_ref().shared_dsl_authority();
            let before = shared.lock().unwrap().state().clone();
            assert_eq!(
                before.model_routing_pending_switch_turns,
                (kind == "pending").then_some(remaining)
            );
            assert_eq!(
                before.model_routing_turn_remaining_turns,
                (kind != "pending").then_some(remaining)
            );
            assert_eq!(
                before.model_routing_turn_override_id.as_deref(),
                (kind != "pending").then_some("finite")
            );
            assert_eq!(
                before.model_routing_pending_switch_request_id.as_deref(),
                match kind {
                    "pending" => Some("finite"),
                    "coexisting" => Some("persistent"),
                    _ => None,
                }
            );
            dsl::MeerkatMachineAuthority::recover_from_state(before.clone()).unwrap();
            driver
                .persist_current_machine_lifecycle("finite routing capture")
                .await
                .unwrap();
            assert_eq!(
                shared.lock().unwrap().state(),
                &before,
                "capture must not clear live routing state"
            );
            let observation = store.observe_machine_lifecycle(&runtime).await.unwrap();
            assert!(matches!(
                observation,
                MachineLifecycleObservation::Decoded { .. }
            ));
            cases.push(Case {
                runtime: runtime.to_string(),
                kind: kind.into(),
                remaining,
            });
        }
    }
    let mut file = std::fs::File::create(root.join("cases.json")).unwrap();
    serde_json::to_writer(&mut file, &cases).unwrap();
    file.sync_all().unwrap();
    eprintln!(
        "FINITE_PERSISTENCE writer carrier={carrier} cases={}",
        cases.len()
    );
}

fn cases(root: &Path) -> Vec<Case> {
    serde_json::from_slice(&std::fs::read(root.join("cases.json")).unwrap()).unwrap()
}

async fn read_cases(root: &Path, carrier: &str, malformed: bool) {
    let store = open_store(root, carrier).await;
    let cases = cases(root);
    assert_eq!(cases.len(), 6);
    for case in &cases {
        let runtime = LogicalRuntimeId::new(case.runtime.clone());
        let before = store.observe_machine_lifecycle(&runtime).await.unwrap();
        let result = reconcile_runtime_authority_for_cold_recovery(
            store.as_ref(),
            &runtime,
            &runtime.session_id().unwrap(),
            &meerkat_core::RuntimeEpochId::new(),
        )
        .await;
        if malformed {
            let MachineLifecycleObservation::Malformed {
                ref detail,
                ref evidence_digest,
                ..
            } = before
            else {
                panic!("injected fields must fail wire decoding: {before:?}");
            };
            assert!(detail.contains("unknown field"), "{detail}");
            assert!(
                FIELDS.iter().any(|field| detail.contains(field)),
                "{detail}"
            );
            assert!(!detail.contains("finite_pending_switch_excludes_active_turn"));
            match result {
                Err(RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: Some(digest),
                    ..
                }) => {
                    assert_eq!(&digest, evidence_digest);
                }
                Err(other) => panic!("wrong cold refusal: {other:?}"),
                Ok(_) => panic!("malformed finite fields reached an authority"),
            }
        } else {
            assert!(matches!(
                before,
                MachineLifecycleObservation::Decoded { .. }
            ));
            let recovered =
                result.expect("fresh cold registration accepts the actual stored record");
            let state = recovered.authority.state();
            assert_eq!(state.model_routing_pending_switch_request_id, None);
            assert_eq!(state.model_routing_pending_switch_turns, None);
            assert_eq!(state.model_routing_turn_override_id, None);
            assert_eq!(state.model_routing_turn_remaining_turns, None);
            assert_eq!(state.lifecycle_phase, dsl::MeerkatPhase::Idle);
            assert_eq!(
                state.session_id,
                Some(dsl::SessionId::from_domain(&runtime.session_id().unwrap()))
            );
            dsl::MeerkatMachineAuthority::recover_from_state(state.clone()).unwrap();
        }
        assert_eq!(
            store.observe_machine_lifecycle(&runtime).await.unwrap(),
            before,
            "neither converged Idle nor malformed lifecycle bytes authorize a rewrite"
        );
        assert!(
            store
                .load_input_states_strict(&runtime)
                .await
                .unwrap()
                .is_empty(),
            "cold registration must not manufacture input work"
        );
        eprintln!(
            "FINITE_PERSISTENCE reader carrier={carrier} kind={} remaining={} malformed={malformed}",
            case.kind, case.remaining
        );
    }
}

#[test]
#[ignore = "process worker, invoked with an explicit root by the two carrier controls"]
fn finite_persistence_process_worker() {
    let Some(root) = std::env::var_os("MEERKAT_FINITE_PERSISTENCE_CHILD_ROOT") else {
        return;
    };
    let carrier = std::env::var("MEERKAT_FINITE_PERSISTENCE_CHILD_CARRIER").unwrap();
    let mode = std::env::var("MEERKAT_FINITE_PERSISTENCE_CHILD_MODE").unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        match mode.as_str() {
            "write" => write_cases(Path::new(&root), &carrier).await,
            "valid" => read_cases(Path::new(&root), &carrier, false).await,
            "malformed" => read_cases(Path::new(&root), &carrier, true).await,
            _ => panic!("unknown worker mode"),
        }
    });
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "re-executes only this test binary to cross the writer/reader process boundary"
)]
fn child(root: &Path, carrier: &str, mode: &str) {
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let stdout_path = root.join(format!("{mode}.stdout"));
    let stderr_path = root.join(format!("{mode}.stderr"));
    let mut child = ChildGuard(
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                WORKER,
                "--test-threads=1",
                "--nocapture",
            ])
            .env("MEERKAT_FINITE_PERSISTENCE_CHILD_ROOT", root)
            .env("MEERKAT_FINITE_PERSISTENCE_CHILD_CARRIER", carrier)
            .env("MEERKAT_FINITE_PERSISTENCE_CHILD_MODE", mode)
            .stdout(std::fs::File::create(&stdout_path).unwrap())
            .stderr(std::fs::File::create(&stderr_path).unwrap())
            .spawn()
            .unwrap(),
    );
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() >= Duration::from_mins(1) {
            let _ = child.0.kill();
            let _ = child.0.wait();
            panic!(
                "{carrier}/{mode} exceeded the child bound\n{}\n{}",
                std::fs::read_to_string(&stdout_path).unwrap_or_default(),
                std::fs::read_to_string(&stderr_path).unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = std::fs::read_to_string(stdout_path).unwrap();
    let stderr = std::fs::read_to_string(stderr_path).unwrap();
    assert!(status.success(), "{carrier}/{mode}: {stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "the exact worker must execute");
    let completed = if mode == "write" {
        stderr
            .matches(&format!(
                "FINITE_PERSISTENCE writer carrier={carrier} cases=6"
            ))
            .count()
    } else {
        stderr
            .matches(&format!("FINITE_PERSISTENCE reader carrier={carrier} "))
            .count()
    };
    assert_eq!(
        completed,
        if mode == "write" { 1 } else { 6 },
        "every child must execute its actual six-case body: {stderr}"
    );
    eprintln!("{stderr}");
}

fn sqlite_rows(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let db = rusqlite::Connection::open(root.join("runtime.sqlite3")).unwrap();
    db.prepare("SELECT runtime_id, runtime_state_json FROM runtime_states ORDER BY runtime_id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn spi_rows(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let image: DiskImage =
        serde_json::from_slice(&std::fs::read(root.join("host.json")).unwrap()).unwrap();
    image
        .scopes
        .into_iter()
        .filter_map(|scope| {
            if scope.kind != ScopeKind::Session {
                return None;
            }
            let head: super::super::codec::ScopeHeadV1 =
                serde_json::from_slice(&scope.head).unwrap();
            let super::super::codec::PinnedV1::Utf8(bytes) = head.pin.get("lc").unwrap() else {
                panic!("small lifecycle stays inline");
            };
            Some((head.key, bytes.as_bytes().to_vec()))
        })
        .collect()
}

fn rows(root: &Path, carrier: &str) -> BTreeMap<String, Vec<u8>> {
    if carrier == "sqlite" {
        sqlite_rows(root)
    } else {
        spi_rows(root)
    }
}

fn host_commits(root: &Path, carrier: &str) -> Option<u64> {
    (carrier == "spi").then(|| {
        let image: DiskImage =
            serde_json::from_slice(&std::fs::read(root.join("host.json")).unwrap()).unwrap();
        image.commits
    })
}

fn with_unknown_finite_fields(bytes: &[u8]) -> Vec<u8> {
    let mut value: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    for field in FIELDS {
        assert!(
            value.get(field).is_none(),
            "finite atoms are absent from actual capture"
        );
    }
    value[FIELDS[0]] = "pending-finite".into();
    value[FIELDS[1]] = 2.into();
    value[FIELDS[2]] = "active-finite".into();
    value[FIELDS[3]] = 1.into();
    serde_json::to_vec(&value).unwrap()
}

fn poison_rows(root: &Path, carrier: &str) {
    if carrier == "sqlite" {
        let old = sqlite_rows(root);
        let db = rusqlite::Connection::open(root.join("runtime.sqlite3")).unwrap();
        for (runtime, bytes) in old {
            assert_eq!(
                db.execute(
                    "UPDATE runtime_states SET runtime_state_json=?1 WHERE runtime_id=?2",
                    rusqlite::params![with_unknown_finite_fields(&bytes), runtime]
                )
                .unwrap(),
                1
            );
        }
    } else {
        let host = DiskHost::open(&root.join("host.json"));
        {
            let mut state = host.inner.state();
            for ((kind, _), scope) in &mut state.scopes {
                if *kind != ScopeKind::Session {
                    continue;
                }
                let mut head: super::super::codec::ScopeHeadV1 =
                    serde_json::from_slice(&scope.head).unwrap();
                let super::super::codec::PinnedV1::Utf8(bytes) = head.pin.get_mut("lc").unwrap()
                else {
                    panic!("small lifecycle stays inline");
                };
                *bytes = String::from_utf8(with_unknown_finite_fields(bytes.as_bytes())).unwrap();
                scope.head = head.encode().unwrap();
            }
        }
        host.persist().unwrap();
    }
}

fn persistence_contract(carrier: &str) {
    let root = tempfile::tempdir().unwrap();
    child(root.path(), carrier, "write");
    let valid = rows(root.path(), carrier);
    assert_eq!(valid.len(), 6);
    for bytes in valid.values() {
        let object: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        for field in FIELDS {
            assert!(object.get(field).is_none());
        }
    }
    let commits = host_commits(root.path(), carrier);
    child(root.path(), carrier, "valid");
    assert_eq!(
        host_commits(root.path(), carrier),
        commits,
        "a converged lifecycle needs no host commit"
    );
    assert_eq!(
        rows(root.path(), carrier),
        valid,
        "valid cold reload keeps exact lifecycle bytes"
    );
    poison_rows(root.path(), carrier);
    let poisoned = rows(root.path(), carrier);
    assert_ne!(poisoned, valid);
    let commits = host_commits(root.path(), carrier);
    child(root.path(), carrier, "malformed");
    assert_eq!(
        host_commits(root.path(), carrier),
        commits,
        "malformed evidence authorizes no host commit"
    );
    assert_eq!(
        rows(root.path(), carrier),
        poisoned,
        "refusal must preserve the evidence bytes"
    );
}

#[test]
fn sqlite_finite_routing_capture_and_cold_reload_keep_the_persistence_boundary() {
    persistence_contract("sqlite");
}

#[test]
fn spi_finite_routing_capture_and_cold_reload_keep_the_persistence_boundary() {
    persistence_contract("spi");
}
