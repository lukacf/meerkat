// Every test here runs on SQLite too and several use the crate's test
// faults: the target needs both features, as the crate's test command
// passes them.
#![cfg(all(feature = "sqlite-store", feature = "test-support"))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]
//! Scoped tool grants through the runtime: the grant service over a store,
//! a served session's grant gate on its runtime bindings, the visibility
//! owner's gate layer and the deadline driver, and grant requests a person
//! approves (`tool_grant.issue` decisions and their executor). Every test
//! runs on the in-memory store and on SQLite, over a host clock the test
//! moves.
//!
//! A served session here is its runtime bindings and the tool scope built
//! over their visibility owner, with the build's grant gate installed: what
//! the factory composes for a gated build. Its boundary is the agent's: the
//! gate's open set, or a closed gate when the grants cannot be read.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use meerkat_core::ToolScope;
use meerkat_core::approval::consent::{
    AuthenticatedApprover, ConsentEligibility, ConsentEligibilityAnswer, ConsentIneligible,
};
use meerkat_core::approval::decision::{
    ApproverId, AttestedDecision, DecisionContractError, DecisionHoldRequest, DecisionId,
    DecisionIngress, DecisionKind, DecisionOperationId, DecisionPhase, DecisionPrincipalKey,
    DecisionReference, DecisionRenderer, DecisionRendering, DecisionRequestBody,
    DecisionSubjectKey, InMemoryDecisionStore, PresentationAudience, PresentationRecord,
    Sha256Digest, StoredDecision,
};
use meerkat_core::approval::{ApprovalAssurance, ApprovalConsentDeliveryState};
use meerkat_core::handles::TurnStateHandle;
use meerkat_core::service::LiveMobIncarnation;
use meerkat_core::session_owner_wake::{
    SessionOwnerWakeFuture, SessionOwnerWakeOutcome, SessionOwnerWakeRegistry, SessionOwnerWaker,
};
use meerkat_core::tool_grant::{
    GatedToolTable, GatedToolView, InstalledToolGrantGate, SessionToolGrants,
    ToolGrantAgentRequest, ToolGrantAgentRequestRefusal, ToolGrantCall, ToolGrantGate, ToolGrantId,
    ToolGrantIssuer, ToolGrantRefusal, ToolGrantSubject, ToolGrantTarget,
};
use meerkat_core::types::{SessionId, ToolDef, ToolName, ToolProvenance, ToolSourceKind};
use meerkat_core::{PrincipalKind, PrincipalRef, RunId, TrustDomainId};
use meerkat_runtime::MeerkatMachine;
use meerkat_runtime::decision::{
    DecisionApproverCurrentness, DecisionClock, DecisionClockError, DecisionError,
    DecisionExecution, DecisionExecutor, DecisionExecutorLoop, DecisionExecutorPass,
    DecisionPassOutcome, DurableDecisionService,
};
use meerkat_runtime::store::{InMemoryRuntimeStore, RuntimeStore, SqliteRuntimeStore};
use meerkat_runtime::tool_grant::{
    RuntimeSessionToolGrants, StoredToolGrant, TOOL_GRANT_ISSUE_BODY, TOOL_GRANT_ISSUE_KIND,
    TOOL_GRANT_ISSUE_RENDERER, ToolGrantAuditEvent, ToolGrantAuditRow, ToolGrantClock,
    ToolGrantClockError, ToolGrantExpiryDriver, ToolGrantIssueBody, ToolGrantIssueExecutor,
    ToolGrantIssueRequest, ToolGrantRefusalKind, ToolGrantRequest, ToolGrantRequestHost,
    ToolGrantRequestNotice, ToolGrantRequestNotices, ToolGrantRequestOrigin,
    ToolGrantRequestOutcome, ToolGrantRequestPolicy, ToolGrantRevocation, ToolGrantService,
    ToolGrantServiceError, ToolGrantStatus, ToolGrantSubjectLife, ToolGrantSubjectObserver,
    ToolGrantSubjectPresence, ToolGrantWindow, hold_tool_grant_request, tool_grant_requests_of,
};

/// The host clock reading every test starts at, in UNIX ms.
const T0: u64 = 1_800_000_000_000;

/// A host clock the test moves.
#[derive(Debug)]
struct FakeClock(AtomicU64);

impl FakeClock {
    fn at(now_ms: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(now_ms)))
    }

    fn set(&self, now_ms: u64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl ToolGrantClock for FakeClock {
    fn now_ms(&self) -> Result<u64, ToolGrantClockError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

#[derive(Debug, Clone, Copy)]
enum Backend {
    Memory,
    Sqlite,
}

const BACKENDS: [Backend; 2] = [Backend::Memory, Backend::Sqlite];

/// A store a test can open again, as a restarted process or another
/// process would: the in-memory store's shared state, or a new SQLite store
/// over the same file.
struct Durable {
    backend: Backend,
    memory: InMemoryRuntimeStore,
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Durable {
    fn new(backend: Backend) -> Self {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("runtime.sqlite3");
        Self {
            backend,
            memory: InMemoryRuntimeStore::new(),
            _dir: dir,
            path,
        }
    }

    fn open(&self) -> Arc<dyn RuntimeStore> {
        match self.backend {
            Backend::Memory => Arc::new(self.memory.clone()),
            Backend::Sqlite => Arc::new(SqliteRuntimeStore::new(self.path.clone()).unwrap()),
        }
    }

    /// A runtime over the store, reading `clock`.
    fn machine(&self, clock: &Arc<FakeClock>) -> Arc<MeerkatMachine> {
        let machine = MeerkatMachine::persistent_without_blobs(self.open()).unwrap();
        machine.set_tool_grant_clock(Arc::clone(clock) as Arc<dyn ToolGrantClock>);
        Arc::new(machine)
    }
}

fn tool(name: &str) -> Arc<ToolDef> {
    Arc::new(
        ToolDef::new(
            name,
            format!("{name} fixture"),
            serde_json::json!({ "type": "object" }),
        )
        .with_provenance(ToolProvenance {
            kind: ToolSourceKind::Callback,
            source_id: name.into(),
            artifact: None,
        }),
    )
}

/// The names the `shell` family provides.
fn shell_family() -> BTreeSet<ToolName> {
    ["shell", "shell_job_status"]
        .into_iter()
        .map(ToolName::from)
        .collect()
}

/// The build's gate: the `shell` family and the single tool `deploy`.
fn gate_table() -> GatedToolTable {
    GatedToolTable::new(
        BTreeMap::from([("shell".to_string(), shell_family())]),
        BTreeSet::from([ToolName::from("deploy")]),
    )
}

fn shell_grant(session_id: &SessionId, lifetime: Duration) -> ToolGrantRequest {
    ToolGrantRequest {
        subject: ToolGrantSubject::session(session_id.clone()),
        target: ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        },
        issuer: ToolGrantIssuer::Operator {
            caller: Some("operator".to_string()),
            decision_ref: None,
        },
        reason: Some("maintenance".to_string()),
        window: ToolGrantWindow::For(lifetime),
        run_scope: None,
    }
}

/// A served session: its tool scope over the runtime's visibility owner,
/// and its grant gate over the runtime's grants, read through that owner.
struct Served {
    turn: Arc<dyn TurnStateHandle>,
    scope: ToolScope,
    gate: ToolGrantGate,
}

/// The build's gate as the visibility owner installs it.
fn gate_install() -> InstalledToolGrantGate {
    InstalledToolGrantGate::names(gate_table().gated_names())
}

async fn serve(machine: &MeerkatMachine, session_id: &SessionId) -> Served {
    serve_subject(machine, session_id, None).await
}

async fn serve_subject(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    member: Option<&ToolGrantSubject>,
) -> Served {
    let bindings = machine
        .prepare_bindings(session_id.clone())
        .await
        .expect("bindings prepare");
    let grants = Arc::clone(
        bindings
            .tool_grants()
            .expect("the runtime carries the session's grants"),
    );
    let grants = match member {
        None => grants,
        Some(ToolGrantSubject::Identity {
            mob_id,
            mob_incarnation,
            identity,
        }) => {
            // Test-only incarnation of a synthetic roster with no running mob.
            #[allow(clippy::disallowed_methods)]
            let incarnation = LiveMobIncarnation::witnessed(mob_incarnation.parse().unwrap());
            grants
                .for_member(
                    &meerkat_core::MobMemberBinding {
                        mob_id: mob_id.clone(),
                        role: "worker".into(),
                        member: identity.clone(),
                    },
                    &incarnation,
                )
                .unwrap()
        }
        Some(_) => panic!("expected an identity subject"),
    };
    let tools: Arc<[Arc<ToolDef>]> = ["read_file", "shell", "shell_job_status", "deploy"]
        .into_iter()
        .map(tool)
        .collect();
    let owner = bindings.tool_visibility_owner().clone();
    let scope =
        ToolScope::new_with_visibility_owner(tools, HashSet::new(), HashSet::new(), owner.clone())
            .expect("tool scope");
    scope
        .replace_tool_grant_gate(gate_install())
        .expect("the build installs its gate");
    Served {
        turn: Arc::clone(bindings.turn_state()),
        scope,
        gate: ToolGrantGate::new(grants, gate_install(), owner),
    }
}

impl Served {
    /// One model-request boundary, as the agent runs it, outside any run: no
    /// MCP server serves these tools, so the view is the machine's gated
    /// names. A window grant opens its names there, a run-scoped grant does
    /// not.
    async fn boundary(&self) -> Result<(), ToolGrantRefusal> {
        let gated = self
            .scope
            .visibility_state()
            .expect("the gate reads")
            .tool_grant_gated_names;
        let view = GatedToolView::new(gated, BTreeMap::new());
        match self.gate.open_names(&view, None).await {
            Ok(open) => {
                self.scope
                    .apply_tool_grant_open_set(open.into_inner().into_iter().collect())
                    .expect("the open set applies");
                Ok(())
            }
            Err(refusal) => {
                self.scope
                    .apply_tool_grant_open_set(BTreeSet::new())
                    .expect("the empty set closes the gate");
                Err(refusal)
            }
        }
    }

    fn visible(&self) -> Vec<String> {
        self.scope
            .visible_tool_names()
            .unwrap()
            .into_iter()
            .map(|name| name.as_str().to_string())
            .collect()
    }

    /// One gated call's admission, as the dispatch gate asks it.
    async fn call(&self, name: &str, call_id: &str) -> Result<(), ToolGrantRefusal> {
        self.gate
            .admit_call(ToolGrantCall {
                name,
                server: None,
                call_id,
                run_id: None,
            })
            .await
    }
}

const OPEN: [&str; 3] = ["read_file", "shell", "shell_job_status"];
const CLOSED: [&str; 1] = ["read_file"];

/// Reopen the store only after the current registration's teardown finishes.
/// A plain unregister can report ongoing cleanup when its caller grace expires.
async fn unregister_before_restart(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    backend: Backend,
) {
    let mut wait = machine.test_witness_next_unregister_wait();
    assert!(
        machine
            .unregister_current_session_registration_until_terminal(session_id)
            .await
            .unwrap(),
        "{backend:?}: expected the current registration to be removed"
    );
    assert_eq!(
        wait.try_recv().unwrap(),
        meerkat_runtime::UnregisterTeardownWaitWitness::UntilTerminal,
        "{backend:?}: restart must wait for terminal teardown"
    );
}

/// The grant's row as stored, read without settling it.
async fn stored(store: &dyn RuntimeStore, grant: &StoredToolGrant) -> StoredToolGrant {
    let bytes = store
        .load_tool_grant(&grant.record.grant_id.to_string())
        .await
        .unwrap()
        .expect("the grant's row");
    serde_json::from_slice(&bytes).unwrap()
}

/// The session's audit rows as stored, read without settling anything.
async fn audit_events(
    store: &dyn RuntimeStore,
    session_id: &SessionId,
) -> Vec<ToolGrantAuditEvent> {
    let key = ToolGrantSubject::session(session_id.clone()).key();
    store
        .read_tool_grant_audit(key.as_str(), None, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, bytes)| ToolGrantAuditRow::decode(&bytes).unwrap().event)
        .collect()
}

/// A session owner that counts the wakes it is asked for.
struct CountingOwner(AtomicUsize);

impl SessionOwnerWaker for CountingOwner {
    fn wake_session_owner(&self, _session_id: &SessionId) -> SessionOwnerWakeFuture {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(SessionOwnerWakeOutcome::Ready) })
    }
}

/// Route `session_id`'s wakes to a counting owner; keep it alive.
fn watch_wakes(session_id: &SessionId) -> Arc<CountingOwner> {
    let owner = Arc::new(CountingOwner(AtomicUsize::new(0)));
    let waker: Arc<dyn SessionOwnerWaker> = owner.clone();
    SessionOwnerWakeRegistry::global().publish(session_id.clone(), Arc::downgrade(&waker));
    owner
}

#[tokio::test]
async fn granted_family_is_visible_until_its_deadline_and_hidden_after() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;

        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            CLOSED,
            "{backend:?}: gated names start closed"
        );

        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        assert_eq!(grant.status, ToolGrantStatus::Active);
        assert_eq!(grant.expires_at_ms, T0 + 60_000);
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: the grant opens its family"
        );

        clock.set(grant.expires_at_ms - 1);
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: one millisecond before the deadline the family is open"
        );

        clock.set(grant.expires_at_ms);
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            CLOSED,
            "{backend:?}: at the deadline the family closes"
        );
        let listed = machine
            .list_tool_grants(&ToolGrantSubject::session(session_id.clone()), None)
            .await
            .unwrap();
        assert_eq!(listed.grants.len(), 1);
        assert_eq!(listed.grants[0].status, ToolGrantStatus::Expired);
        assert_eq!(listed.grants[0].ended_at_ms, Some(grant.expires_at_ms));
    }
}

#[tokio::test]
async fn dispatch_after_the_deadline_is_refused_although_the_boundary_showed_the_tool() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        served.boundary().await.unwrap();
        assert_eq!(served.visible(), OPEN);

        // The boundary showed the tool; the call is adjudicated at the
        // deadline. The deadline timer is a true observer of the same
        // expiry, and whichever observes it first records it. This row is
        // about the call's own observation, so the timer is disarmed before
        // the clock moves.
        machine.tool_grant_deadlines().disarm(&session_id);
        clock.set(grant.expires_at_ms);
        let refusal = served
            .call("shell", "call-at-deadline")
            .await
            .expect_err("a call adjudicated at the deadline is refused");
        assert_eq!(
            refusal,
            ToolGrantRefusal::Expired {
                grant_id: grant.record.grant_id.clone(),
                expires_at_ms: grant.expires_at_ms,
            },
            "{backend:?}"
        );
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: no boundary ran since the one that showed the tool"
        );

        let store = durable.open();
        assert_eq!(
            stored(&*store, &grant).await.status,
            ToolGrantStatus::Expired,
            "{backend:?}: the dispatch recorded the expiry it observed"
        );
        let events = audit_events(&*store, &session_id).await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Expired {
                        driver: ToolGrantExpiryDriver::Dispatch,
                        ..
                    },
                    ToolGrantAuditEvent::Refused {
                        reason: ToolGrantRefusalKind::Expired,
                        ..
                    },
                ]
            ),
            "{backend:?}: {events:?}"
        );
    }
}

#[tokio::test]
async fn expired_grant_stays_expired_across_restart_and_clock_rollback() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        clock.set(grant.expires_at_ms + 5);
        served.boundary().await.unwrap();
        assert_eq!(served.visible(), CLOSED);
        drop(served);
        unregister_before_restart(&machine, &session_id, backend).await;
        drop(machine);

        // A restarted process whose clock rolled back before the deadline.
        clock.set(grant.expires_at_ms - 30_000);
        let machine = durable.machine(&clock);
        let served = serve(&machine, &session_id).await;
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            CLOSED,
            "{backend:?}: an expired grant opens nothing after a rollback"
        );
        let refusal = served
            .call("shell", "call-after-rollback")
            .await
            .expect_err("an expired grant admits nothing after a rollback");
        assert!(
            matches!(refusal, ToolGrantRefusal::Expired { .. }),
            "{backend:?}: {refusal:?}"
        );
        let listed = machine
            .list_tool_grants(&ToolGrantSubject::session(session_id.clone()), None)
            .await
            .unwrap();
        assert_eq!(listed.grants[0].status, ToolGrantStatus::Expired);
        assert_eq!(
            listed.grants[0].ended_at_ms,
            Some(grant.expires_at_ms + 5),
            "{backend:?}: the expiry keeps the reading that observed it"
        );
    }
}

#[tokio::test]
async fn live_grant_keeps_its_deadline_across_restart() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        served.boundary().await.unwrap();
        assert_eq!(served.visible(), OPEN);
        drop(served);
        unregister_before_restart(&machine, &session_id, backend).await;
        drop(machine);

        clock.set(T0 + 30_000);
        let machine = durable.machine(&clock);
        let listed = machine
            .list_tool_grants(&ToolGrantSubject::session(session_id.clone()), None)
            .await
            .unwrap();
        assert_eq!(
            listed.grants[0].status,
            ToolGrantStatus::Active,
            "{backend:?}"
        );
        assert_eq!(
            listed.grants[0].expires_at_ms, grant.expires_at_ms,
            "{backend:?}"
        );

        let served = serve(&machine, &session_id).await;
        assert_eq!(
            served.visible(),
            CLOSED,
            "{backend:?}: a restored gate starts closed until its first boundary"
        );
        served.boundary().await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");
        served.call("shell", "call-after-restart").await.unwrap();

        clock.set(grant.expires_at_ms);
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            CLOSED,
            "{backend:?}: the deadline did not move"
        );
    }
}

#[tokio::test]
async fn listing_an_unserved_session_settles_due_grants_without_registering_it() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let wakes = watch_wakes(&session_id);
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            None,
            "{backend:?}: an unserved session is not armed"
        );

        clock.set(grant.expires_at_ms + 1);
        let subject = ToolGrantSubject::session(session_id.clone());
        let listed = machine.list_tool_grants(&subject, None).await.unwrap();
        assert_eq!(
            listed.grants[0].status,
            ToolGrantStatus::Expired,
            "{backend:?}"
        );
        assert_eq!(listed.grants[0].ended_at_ms, Some(grant.expires_at_ms + 1));
        let audit = machine
            .read_tool_grant_audit(&subject, None, 10)
            .await
            .unwrap();
        assert!(
            matches!(
                audit
                    .rows
                    .iter()
                    .map(|record| &record.row.event)
                    .collect::<Vec<_>>()
                    .as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Expired {
                        driver: ToolGrantExpiryDriver::Read,
                        ..
                    },
                ]
            ),
            "{backend:?}: {audit:?}"
        );
        assert!(
            !machine.contains_session(&session_id).await,
            "{backend:?}: nothing registered the session"
        );
        assert_eq!(
            wakes.0.load(Ordering::SeqCst),
            0,
            "{backend:?}: nothing woke the session's owner"
        );
    }
}

#[tokio::test]
async fn deadline_timer_expires_served_session_grants_without_waking() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let _served = serve(&machine, &session_id).await;
        let wakes = watch_wakes(&session_id);
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_millis(200)), None)
            .await
            .unwrap();
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            Some(grant.expires_at_ms),
            "{backend:?}: a grant on a served session arms its deadline"
        );

        // The deadline passes with no boundary, dispatch or read.
        clock.set(grant.expires_at_ms);
        let store = durable.open();
        let mut expired = None;
        for _ in 0..200 {
            let row = stored(&*store, &grant).await;
            if row.status == ToolGrantStatus::Expired {
                expired = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let expired = expired.expect("the deadline timer expires the grant");
        assert_eq!(expired.ended_at_ms, Some(grant.expires_at_ms));
        let events = audit_events(&*store, &session_id).await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Expired {
                        driver: ToolGrantExpiryDriver::Timer,
                        ..
                    },
                ]
            ),
            "{backend:?}: {events:?}"
        );
        assert_eq!(
            wakes.0.load(Ordering::SeqCst),
            0,
            "{backend:?}: the timer woke nothing"
        );
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            None,
            "{backend:?}: no live grant is left to arm"
        );
    }
}

#[tokio::test]
async fn revoke_through_another_service_instance_is_refused_at_the_next_dispatch() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        served.boundary().await.unwrap();
        served.call("shell", "call-before-revoke").await.unwrap();

        // Another process's grant service over the same store.
        let other = ToolGrantService::new(durable.open());
        other.set_clock(Arc::clone(&clock) as Arc<dyn ToolGrantClock>);
        let revoked = other
            .revoke(
                &grant.record.grant_id,
                ToolGrantRevocation {
                    actor: Some("operator".to_string()),
                    reason: Some("window closed early".to_string()),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            revoked.grant.status,
            ToolGrantStatus::Revoked,
            "{backend:?}"
        );
        assert!(revoked.changed, "{backend:?}: this revoke ended the grant");

        let refusal = served
            .call("shell", "call-after-revoke")
            .await
            .expect_err("the next dispatch refuses a grant revoked elsewhere");
        assert_eq!(
            refusal,
            ToolGrantRefusal::Revoked {
                grant_id: grant.record.grant_id.clone(),
            },
            "{backend:?}"
        );
        served.boundary().await.unwrap();
        assert_eq!(served.visible(), CLOSED, "{backend:?}");
    }
}

#[tokio::test]
async fn lifecycle_audit_rows_commit_with_the_row_and_refusals_append() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let served = serve(&machine, &session_id).await;
        let store = durable.open();

        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        assert_eq!(stored(&*store, &grant).await, grant);
        assert!(
            matches!(
                audit_events(&*store, &session_id).await.as_slice(),
                [ToolGrantAuditEvent::Granted { .. }]
            ),
            "{backend:?}: the grant's row and its audit row commit together"
        );

        served.call("shell", "call-admitted").await.unwrap();
        assert_eq!(
            audit_events(&*store, &session_id).await.len(),
            1,
            "{backend:?}: an admission appends nothing"
        );

        let refusal = served
            .call("deploy", "call-ungranted")
            .await
            .expect_err("no grant covers deploy");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");

        clock.set(T0 + 10_000);
        let revoked = machine
            .revoke_tool_grant(
                &grant.record.grant_id,
                ToolGrantRevocation {
                    actor: Some("operator".to_string()),
                    reason: Some("done".to_string()),
                },
            )
            .await
            .unwrap();
        assert!(
            revoked.changed,
            "{backend:?}: the first revoke ends the grant"
        );
        assert_eq!(
            stored(&*store, &grant).await.status,
            ToolGrantStatus::Revoked
        );
        let refusal = served
            .call("shell", "call-after-revoke")
            .await
            .expect_err("a revoked grant admits nothing");
        assert!(matches!(refusal, ToolGrantRefusal::Revoked { .. }));

        // A revoke of a grant that already ended changes nothing and records
        // nothing.
        let again = machine
            .revoke_tool_grant(&grant.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        assert_eq!(again.grant.status, ToolGrantStatus::Revoked);
        assert!(
            !again.changed,
            "{backend:?}: a second revoke changes nothing"
        );

        let grant_id = grant.record.grant_id.clone();
        let events = audit_events(&*store, &session_id).await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Refused {
                        reason: ToolGrantRefusalKind::Required,
                        grant_id: None,
                        ..
                    },
                    ToolGrantAuditEvent::Revoked {
                        observed_at_ms: 1_800_000_010_000,
                        ..
                    },
                    ToolGrantAuditEvent::Refused {
                        reason: ToolGrantRefusalKind::Revoked,
                        grant_id: Some(_),
                        ..
                    },
                ]
            ),
            "{backend:?}: {events:?}"
        );
        match &events[1] {
            ToolGrantAuditEvent::Refused { tool, call_id, .. } => {
                assert_eq!(tool.as_str(), "deploy");
                assert_eq!(call_id, "call-ungranted");
            }
            other => panic!("{backend:?}: expected the refusal row, got {other:?}"),
        }
        match &events[2] {
            ToolGrantAuditEvent::Revoked {
                grant_id: revoked,
                actor,
                reason,
                ..
            } => {
                assert_eq!(revoked, &grant_id);
                assert_eq!(actor.as_deref(), Some("operator"));
                assert_eq!(reason.as_deref(), Some("done"));
            }
            other => panic!("{backend:?}: expected the revoke row, got {other:?}"),
        }

        let page = machine
            .read_tool_grant_audit(&subject, Some(0), 2)
            .await
            .unwrap();
        assert_eq!(
            page.rows
                .iter()
                .map(|record| record.sequence)
                .collect::<Vec<_>>(),
            [1, 2],
            "{backend:?}: the log reads from a cursor, at most a limit"
        );
    }
}

/// A row this binary cannot read (written by a newer binary, or damaged)
/// admits nothing and blocks nothing: the subject's readable live grant still
/// opens and admits its names, every other gated name stays closed, a list
/// reports the row as unreadable, and a revoke of it is refused.
#[tokio::test]
async fn an_unreadable_row_admits_nothing_and_blocks_no_readable_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let served = serve(&machine, &session_id).await;
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();
        let unreadable_id = ToolGrantId::mint();
        assert!(
            durable
                .open()
                .put_tool_grant_if_absent(
                    &unreadable_id.to_string(),
                    subject.key().as_str(),
                    br#"{"written_by":"a newer binary"}"#,
                    &[],
                )
                .await
                .unwrap()
        );

        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: the readable live grant still opens its family"
        );
        served.call("shell", "call-covered").await.unwrap();
        let refusal = served
            .call("deploy", "call-uncovered")
            .await
            .expect_err("no readable grant covers deploy");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");

        let listed = machine.list_tool_grants(&subject, None).await.unwrap();
        assert_eq!(listed.grants.len(), 1, "{backend:?}");
        assert_eq!(listed.grants[0].record.grant_id, grant.record.grant_id);
        assert_eq!(listed.unreadable.len(), 1, "{backend:?}");
        assert_eq!(listed.unreadable[0].grant_id, unreadable_id.to_string());

        let refused = machine
            .revoke_tool_grant(&unreadable_id, ToolGrantRevocation::default())
            .await
            .expect_err("an unreadable row cannot be revoked");
        assert!(
            matches!(
                &refused,
                ToolGrantServiceError::CorruptRow { grant_id, .. }
                    if *grant_id == unreadable_id.to_string()
            ),
            "{backend:?}: {refused:?}"
        );
    }
}

/// An audit row this binary cannot read (an event kind a newer binary
/// wrote) is reported in its page as unreadable, and the rest of the page
/// is served: the log stays auditable.
#[tokio::test]
async fn an_unreadable_audit_row_is_reported_and_the_rest_of_the_page_served() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        durable
            .open()
            .append_tool_grant_audit(
                subject.key().as_str(),
                &[br#"{"at_ms":1,"event":{"kind":"activated"}}"#.to_vec()],
            )
            .await
            .unwrap();
        let grant = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
            .await
            .unwrap();

        let page = machine
            .read_tool_grant_audit(&subject, None, 10)
            .await
            .unwrap();
        assert_eq!(page.len(), 2, "{backend:?}: {page:?}");
        assert_eq!(page.unreadable.len(), 1, "{backend:?}: {page:?}");
        assert_eq!(page.unreadable[0].sequence, 0, "{backend:?}");
        assert_eq!(
            page.rows.len(),
            1,
            "{backend:?}: the rest of the page is served"
        );
        assert_eq!(page.rows[0].sequence, 1, "{backend:?}");
        assert!(
            matches!(
                &page.rows[0].row.event,
                ToolGrantAuditEvent::Granted { grant_id, .. }
                    if *grant_id == grant.record.grant_id
            ),
            "{backend:?}: {page:?}"
        );
        assert_eq!(page.last_sequence(), Some(1), "{backend:?}");
    }
}

/// Settling arms the deadline driver only for a grant still live at the
/// reading: a revoked grant whose deadline lies ahead arms nothing, and a
/// live grant arms its own deadline.
#[tokio::test]
async fn settling_arms_no_deadline_for_a_revoked_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        // Granted and revoked while no runtime serves the session, so nothing
        // is armed yet.
        let revoked = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(10)), None)
            .await
            .unwrap();
        machine
            .revoke_tool_grant(&revoked.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        let _served = serve(&machine, &session_id).await;
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            None,
            "{backend:?}"
        );

        let listed = machine.list_tool_grants(&subject, None).await.unwrap();
        assert_eq!(
            listed.grants[0].status,
            ToolGrantStatus::Revoked,
            "{backend:?}"
        );
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            None,
            "{backend:?}: a revoked grant arms no deadline, though its deadline lies ahead"
        );

        let live = machine
            .grant_tool(shell_grant(&session_id, Duration::from_mins(5)), None)
            .await
            .unwrap();
        machine.tool_grant_deadlines().disarm(&session_id);
        machine.list_tool_grants(&subject, None).await.unwrap();
        assert_eq!(
            machine.tool_grant_deadlines().armed_deadline(
                &session_id,
                &ToolGrantSubject::session(session_id.clone()).key()
            ),
            Some(live.expires_at_ms),
            "{backend:?}: a live grant arms its own deadline"
        );
    }
}

#[tokio::test]
async fn grant_store_failure_closes_the_gate() {
    let durable = Durable::new(Backend::Memory);
    let clock = FakeClock::at(T0);
    let machine = durable.machine(&clock);
    let session_id = SessionId::new();
    let served = serve(&machine, &session_id).await;
    machine
        .grant_tool(shell_grant(&session_id, Duration::from_mins(1)), None)
        .await
        .unwrap();
    served.boundary().await.unwrap();
    assert_eq!(served.visible(), OPEN);

    durable
        .memory
        .fail_tool_grant_store_for_test(Some("grant store offline"));
    let refusal = served
        .boundary()
        .await
        .expect_err("a boundary that cannot read the grants closes the gate");
    assert!(
        matches!(refusal, ToolGrantRefusal::Unavailable { .. }),
        "{refusal:?}"
    );
    assert_eq!(served.visible(), CLOSED);
    let refusal = served
        .call("shell", "call-while-offline")
        .await
        .expect_err("a dispatch that cannot read the grants is refused");
    assert!(
        matches!(refusal, ToolGrantRefusal::Unavailable { .. }),
        "{refusal:?}"
    );

    durable.memory.fail_tool_grant_store_for_test(None);
    served.boundary().await.unwrap();
    assert_eq!(
        served.visible(),
        OPEN,
        "the next readable boundary opens it again"
    );
}

// ===========================================================================
// Run scope
// ===========================================================================

/// The shell family for `lifetime`, scoped to the run `run_id`.
fn run_scoped_shell_grant(
    session_id: &SessionId,
    run_id: &meerkat_core::RunId,
    lifetime: Duration,
) -> ToolGrantRequest {
    ToolGrantRequest {
        run_scope: Some(run_id.clone()),
        ..shell_grant(session_id, lifetime)
    }
}

/// The single tool `deploy` for `lifetime`, bounded by its window only.
fn deploy_window_grant(session_id: &SessionId, lifetime: Duration) -> ToolGrantRequest {
    ToolGrantRequest {
        target: ToolGrantTarget::Tool {
            name: ToolName::from("deploy"),
        },
        ..shell_grant(session_id, lifetime)
    }
}

fn start_turn(turn: &dyn TurnStateHandle, run: &RunId) {
    use meerkat_core::turn_execution_authority::{ContentShape, TurnPrimitiveKind};
    turn.start_conversation_run(
        run.clone(),
        TurnPrimitiveKind::ConversationTurn,
        ContentShape::Conversation,
        false,
        false,
        0,
    )
    .unwrap();
    turn.primitive_applied(run.clone()).unwrap();
}

fn cancel_turn(turn: &dyn TurnStateHandle, run: &RunId) {
    turn.cancel_now(run.clone()).unwrap();
    turn.cancellation_observed(run.clone()).unwrap();
}

impl Served {
    /// One model-request boundary of the run `run_id`: no MCP server serves
    /// these tools, so the view is the machine's gated names.
    async fn boundary_in(
        &self,
        run_id: Option<&meerkat_core::RunId>,
    ) -> Result<(), ToolGrantRefusal> {
        let gated = self
            .scope
            .visibility_state()
            .expect("the gate reads")
            .tool_grant_gated_names;
        let view = GatedToolView::new(gated, BTreeMap::new());
        match self.gate.open_names(&view, run_id).await {
            Ok(open) => {
                self.scope
                    .apply_tool_grant_open_set(open.into_inner().into_iter().collect())
                    .expect("the open set applies");
                Ok(())
            }
            Err(refusal) => {
                self.scope
                    .apply_tool_grant_open_set(BTreeSet::new())
                    .expect("the empty set closes the gate");
                Err(refusal)
            }
        }
    }

    /// One gated call of the run `run_id`, or of no run.
    async fn call_in(
        &self,
        name: &str,
        call_id: &str,
        run_id: Option<&meerkat_core::RunId>,
    ) -> Result<(), ToolGrantRefusal> {
        self.gate
            .admit_call(ToolGrantCall {
                name,
                server: None,
                call_id,
                run_id,
            })
            .await
    }
}

#[tokio::test]
async fn a_run_scoped_grant_admits_only_its_run() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let run_1 = meerkat_core::RunId::new();
        let run_2 = meerkat_core::RunId::new();

        let grant = machine
            .grant_tool(
                run_scoped_shell_grant(&session_id, &run_1, Duration::from_mins(10)),
                Some(&session_id),
            )
            .await
            .unwrap();
        assert_eq!(grant.status, ToolGrantStatus::Active, "{backend:?}");
        assert_eq!(grant.run_scope, Some(run_1.clone()), "{backend:?}");

        // Its own run: the boundary shows the family, and a call is handed on.
        start_turn(served.turn.as_ref(), &run_1);
        served.boundary_in(Some(&run_1)).await.unwrap();
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: its run sees the family"
        );
        served
            .turn
            .llm_returned_tool_calls(run_1.clone(), 1)
            .unwrap();
        served
            .call_in("shell", "call-in-its-run", Some(&run_1))
            .await
            .expect("a call of the grant's own run is admitted");

        // A caller presenting an unowned run cannot retire the current grant.
        let refusal = served
            .call_in("shell", "call-in-another-run", Some(&run_2))
            .await
            .expect_err("a call of another run is refused");
        assert!(
            matches!(refusal, ToolGrantRefusal::Unavailable { .. }),
            "{backend:?}"
        );
        assert_eq!(
            stored(&*durable.open(), &grant).await.status,
            ToolGrantStatus::Active
        );

        let listed = machine
            .list_tool_grants(
                &ToolGrantSubject::session(session_id.clone()),
                Some(&session_id),
            )
            .await
            .unwrap();
        assert_eq!(listed.grants.len(), 1, "{backend:?}");
        assert_eq!(
            listed.grants[0].run_scope,
            Some(run_1.clone()),
            "{backend:?}: the listing names the grant's run"
        );
    }
}

/// The clock runs after the store reads. Cancel at that precise point,
/// leaving the grant active as if its run-end notification were lost.
#[tokio::test]
async fn cancellation_after_grant_reads_closes_both_window_and_scoped_dispatch() {
    struct CancelAtObservation {
        turn: Arc<dyn TurnStateHandle>,
        run: RunId,
    }

    impl ToolGrantClock for CancelAtObservation {
        fn now_ms(&self) -> Result<u64, ToolGrantClockError> {
            self.turn.cancel_now(self.run.clone()).unwrap();
            Ok(T0)
        }
    }

    for backend in BACKENDS {
        for scoped in [false, true] {
            let durable = Durable::new(backend);
            let machine = durable.machine(&FakeClock::at(T0));
            let session = SessionId::new();
            let served = serve(&machine, &session).await;
            let run = RunId::new();
            start_turn(served.turn.as_ref(), &run);
            let mut request = shell_grant(&session, Duration::from_mins(10));
            request.run_scope = scoped.then(|| run.clone());
            // Issue directly so the clock belongs only to this dispatch.
            let grant = machine.tool_grant_service().grant(request).await.unwrap();
            served.turn.llm_returned_tool_calls(run.clone(), 1).unwrap();
            machine.set_tool_grant_clock(Arc::new(CancelAtObservation {
                turn: Arc::clone(&served.turn),
                run: run.clone(),
            }));
            let refused = served
                .gate
                .admit_dispatch("shell", "late", Some(&run), &[])
                .await
                .expect_err("the generated turn is already cancelling");
            assert!(matches!(
                refused.refusal,
                ToolGrantRefusal::Unavailable { .. }
            ));
            let store = durable.open();
            assert_eq!(stored(&*store, &grant).await, grant, "{backend:?}");
            assert!(matches!(
                audit_events(&*store, &session).await.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Refused {
                        reason: ToolGrantRefusalKind::Unavailable,
                        ..
                    }
                ]
            ));
        }
    }
}

#[tokio::test]
async fn stale_boundary_and_dispatch_cannot_retire_the_replacement_runs_only_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let machine = durable.machine(&FakeClock::at(T0));
        let session = SessionId::new();
        let served = serve(&machine, &session).await;
        let earlier = RunId::new();
        let current = RunId::new();
        start_turn(served.turn.as_ref(), &earlier);
        served
            .turn
            .llm_returned_tool_calls(earlier.clone(), 1)
            .unwrap();
        cancel_turn(served.turn.as_ref(), &earlier);
        start_turn(served.turn.as_ref(), &current);
        let grant = machine
            .grant_tool(
                run_scoped_shell_grant(&session, &current, Duration::from_mins(10)),
                Some(&session),
            )
            .await
            .unwrap();
        assert!(matches!(
            served.boundary_in(Some(&earlier)).await,
            Err(ToolGrantRefusal::Unavailable { .. })
        ));
        served.boundary_in(Some(&current)).await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");
        served
            .turn
            .llm_returned_tool_calls(current.clone(), 1)
            .unwrap();
        let refused = served
            .gate
            .admit_dispatch("shell", "late", Some(&earlier), &[])
            .await
            .expect_err("the earlier call cannot retire the new grant");
        assert!(matches!(
            refused.refusal,
            ToolGrantRefusal::Unavailable { .. }
        ));
        served
            .gate
            .admit_dispatch("shell", "live", Some(&current), &[])
            .await
            .expect("the current call still owns the grant");
        let store = durable.open();
        assert_eq!(stored(&*store, &grant).await, grant, "{backend:?}");
        assert!(
            !audit_events(&*store, &session)
                .await
                .iter()
                .any(|event| matches!(event, ToolGrantAuditEvent::RunEnded { .. }))
        );
    }
}

#[tokio::test]
async fn run_end_ends_the_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let run_1 = meerkat_core::RunId::new();
        let run_2 = meerkat_core::RunId::new();

        let scoped = machine
            .grant_tool(
                run_scoped_shell_grant(&session_id, &run_1, Duration::from_mins(10)),
                Some(&session_id),
            )
            .await
            .unwrap();
        let window = machine
            .grant_tool(
                deploy_window_grant(&session_id, Duration::from_mins(10)),
                Some(&session_id),
            )
            .await
            .unwrap();
        start_turn(served.turn.as_ref(), &run_1);
        served.boundary_in(Some(&run_1)).await.unwrap();
        assert_eq!(
            served.visible(),
            ["deploy", "read_file", "shell", "shell_job_status"],
            "{backend:?}"
        );

        // The run ends: the session runtime signals it through the seam.
        clock.set(T0 + 1_000);
        served
            .gate
            .end_run(&run_1)
            .await
            .expect("the run's end is recorded");

        let store = durable.open();
        let ended = stored(&*store, &scoped).await;
        assert_eq!(ended.status, ToolGrantStatus::RunEnded, "{backend:?}");
        assert_eq!(ended.ended_at_ms, Some(T0 + 1_000), "{backend:?}");
        assert_eq!(
            stored(&*store, &window).await.status,
            ToolGrantStatus::Active,
            "{backend:?}: a window grant outlives the run"
        );
        let events = audit_events(&*store, &session_id).await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::RunEnded {
                        observed_at_ms,
                        driver: ToolGrantExpiryDriver::Run,
                        ..
                    },
                ] if *observed_at_ms == T0 + 1_000
            ),
            "{backend:?}: {events:?}"
        );

        // The next run's first boundary shows only what the window grant opens.
        cancel_turn(served.turn.as_ref(), &run_1);
        start_turn(served.turn.as_ref(), &run_2);
        served.boundary_in(Some(&run_2)).await.unwrap();
        assert_eq!(served.visible(), ["deploy", "read_file"], "{backend:?}");

        // Ending the run again changes nothing.
        served.gate.end_run(&run_1).await.unwrap();
        assert_eq!(
            audit_events(&*store, &session_id).await.len(),
            3,
            "{backend:?}: one end is recorded once"
        );
    }
}

#[tokio::test]
async fn a_later_run_ends_a_stale_run_scoped_grant_at_use() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let run_1 = meerkat_core::RunId::new();
        let run_2 = meerkat_core::RunId::new();

        // The run's end signal is lost (a crash, a dropped run): the grant
        // still reads active.
        let grant = machine
            .grant_tool(
                run_scoped_shell_grant(&session_id, &run_1, Duration::from_mins(10)),
                Some(&session_id),
            )
            .await
            .unwrap();
        start_turn(served.turn.as_ref(), &run_1);
        served.boundary_in(Some(&run_1)).await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");

        // The session's next run: its first boundary ends the stale grant,
        // because a session has one current run.
        clock.set(T0 + 2_000);
        cancel_turn(served.turn.as_ref(), &run_1);
        start_turn(served.turn.as_ref(), &run_2);
        served.boundary_in(Some(&run_2)).await.unwrap();
        assert_eq!(served.visible(), CLOSED, "{backend:?}");
        let store = durable.open();
        let ended = stored(&*store, &grant).await;
        assert_eq!(ended.status, ToolGrantStatus::RunEnded, "{backend:?}");
        assert_eq!(ended.ended_at_ms, Some(T0 + 2_000), "{backend:?}");

        // A dispatch of a later run ends a stale grant the same way.
        let run_3 = meerkat_core::RunId::new();
        let deploy = machine
            .grant_tool(
                ToolGrantRequest {
                    run_scope: Some(run_2.clone()),
                    ..deploy_window_grant(&session_id, Duration::from_mins(10))
                },
                Some(&session_id),
            )
            .await
            .unwrap();
        clock.set(T0 + 3_000);
        cancel_turn(served.turn.as_ref(), &run_2);
        start_turn(served.turn.as_ref(), &run_3);
        served
            .turn
            .llm_returned_tool_calls(run_3.clone(), 1)
            .unwrap();
        let refusal = served
            .call_in("deploy", "call-in-a-later-run", Some(&run_3))
            .await
            .expect_err("a later run's call is refused");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");
        assert_eq!(
            stored(&*store, &deploy).await.status,
            ToolGrantStatus::RunEnded,
            "{backend:?}"
        );

        let events = audit_events(&*store, &session_id).await;
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::RunEnded {
                        driver: ToolGrantExpiryDriver::Boundary,
                        ..
                    },
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::RunEnded {
                        driver: ToolGrantExpiryDriver::Dispatch,
                        ..
                    },
                    ToolGrantAuditEvent::Refused {
                        reason: ToolGrantRefusalKind::Required,
                        ..
                    },
                ]
            ),
            "{backend:?}: {events:?}"
        );
    }
}

#[tokio::test]
async fn a_host_call_outside_a_run_is_refused_without_ending_the_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let served = serve(&machine, &session_id).await;
        let run_1 = meerkat_core::RunId::new();

        let grant = machine
            .grant_tool(
                run_scoped_shell_grant(&session_id, &run_1, Duration::from_mins(10)),
                Some(&session_id),
            )
            .await
            .unwrap();
        let refusal = served
            .call_in("shell", "host-call", None)
            .await
            .expect_err("a call outside any run is refused");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");
        let store = durable.open();
        assert_eq!(
            stored(&*store, &grant).await.status,
            ToolGrantStatus::Active,
            "{backend:?}: the refusal ends nothing"
        );
        // A boundary outside a run opens nothing either, and ends nothing.
        served.boundary_in(None).await.unwrap();
        assert_eq!(served.visible(), CLOSED, "{backend:?}");
        assert_eq!(
            stored(&*store, &grant).await.status,
            ToolGrantStatus::Active,
            "{backend:?}"
        );

        // The grant's own run still uses it.
        start_turn(served.turn.as_ref(), &run_1);
        served.boundary_in(Some(&run_1)).await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");
        served
            .turn
            .llm_returned_tool_calls(run_1.clone(), 1)
            .unwrap();
        served
            .call_in("shell", "call-in-its-run", Some(&run_1))
            .await
            .unwrap();
    }
}

/// A process dies while a run that holds a run-scoped grant is open. At the
/// next start, durable-tail recovery commits the run's tail as interrupted:
/// the run is over, so its run-scoped grants end with it. A window grant and
/// a grant of another run are left as they are.
#[tokio::test]
async fn durable_tail_recovery_of_an_interrupted_run_ends_its_run_scoped_grants() {
    use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
    use meerkat_core::types::{
        AssistantBlock, BlockAssistantMessage, Message, StopReason, ToolResult,
        TranscriptMessageIdentity, UserMessage,
    };
    use meerkat_runtime::identifiers::LogicalRuntimeId;
    use meerkat_runtime::recovery::{DurableTailRecoveryOutcome, recover_durable_tail};
    use meerkat_runtime::store::{PreparedRuntimeSessionCommit, PreparedWholeBlobProvisionalTail};

    let store = InMemoryRuntimeStore::new();
    let grants = ToolGrantService::new(Arc::new(store.clone()));
    let run_id = meerkat_core::RunId::new();
    let other_run = meerkat_core::RunId::new();
    let mut committed = meerkat_core::Session::new();
    committed.push(Message::User(UserMessage::text("run the shell")));
    let session_id = committed.id().clone();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);

    let scoped = grants
        .grant(run_scoped_shell_grant(
            &session_id,
            &run_id,
            Duration::from_hours(1),
        ))
        .await
        .unwrap();
    let other = grants
        .grant(ToolGrantRequest {
            run_scope: Some(other_run.clone()),
            ..deploy_window_grant(&session_id, Duration::from_hours(1))
        })
        .await
        .unwrap();
    let window = grants
        .grant(deploy_window_grant(&session_id, Duration::from_hours(1)))
        .await
        .unwrap();

    let committed_authority = store
        .commit_prepared_session_boundary(
            &runtime_id,
            PreparedRuntimeSessionCommit::snapshot_only(
                BoundSessionCommit::sealed(Arc::new(committed.clone())).unwrap(),
            ),
        )
        .await
        .unwrap()
        .authority()
        .and_then(|authority| authority.whole_blob())
        .cloned()
        .expect("the first boundary returns WholeBlob store authority");
    let mut interrupted = committed;
    interrupted.push(Message::BlockAssistant(BlockAssistantMessage {
        blocks: vec![AssistantBlock::ToolUse {
            id: "shell-call".to_string(),
            name: "shell".to_string(),
            args: serde_json::value::RawValue::from_string("{}".to_string()).unwrap(),
            meta: None,
        }],
        stop_reason: Some(StopReason::ToolUse),
        identity: TranscriptMessageIdentity::default().with_run_id(run_id.clone()),
        created_at: meerkat_core::types::message_timestamp_now(),
        assistant_message_id: None,
    }));
    interrupted.push(Message::tool_results(vec![ToolResult::new(
        "shell-call".to_string(),
        "partial output".to_string(),
        false,
    )]));
    let candidate = BoundSessionCommit::sealed(Arc::new(interrupted)).unwrap();
    store
        .write_prepared_whole_blob_provisional_tail(
            &runtime_id,
            PreparedWholeBlobProvisionalTail::prepare(
                committed_authority,
                run_id.clone(),
                1,
                &candidate,
            )
            .unwrap(),
        )
        .await
        .unwrap();

    let outcome = recover_durable_tail(&store, &session_id)
        .await
        .expect("the interrupted run's tail recovers");
    assert!(
        matches!(outcome, DurableTailRecoveryOutcome::Committed { .. }),
        "{outcome:?}"
    );

    assert_eq!(
        stored(&store, &scoped).await.status,
        ToolGrantStatus::RunEnded,
        "the recovered run's grant ended with it"
    );
    assert_eq!(stored(&store, &other).await.status, ToolGrantStatus::Active);
    assert_eq!(
        stored(&store, &window).await.status,
        ToolGrantStatus::Active
    );
    let events = audit_events(&store, &session_id).await;
    assert!(
        events.iter().any(|event| matches!(
            event,
            ToolGrantAuditEvent::RunEnded {
                grant_id,
                driver: ToolGrantExpiryDriver::Recovery,
                ..
            } if *grant_id == scoped.record.grant_id
        )),
        "{events:?}"
    );
}

// ---------------------------------------------------------------------------
// Approval-carried grants: `tool_grant.issue` decisions
// ---------------------------------------------------------------------------

/// The decision owner reads the same clock as the grant service.
impl DecisionClock for FakeClock {
    fn now_ms(&self) -> Result<u64, DecisionClockError> {
        Ok(self.0.load(Ordering::SeqCst))
    }
}

fn principal_of(kind: PrincipalKind, id: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        kind,
        id,
        TrustDomainId::new("example.org").expect("trust domain"),
    )
    .expect("qualified principal")
}

/// The principal a host's request names as its requester.
fn host_requester() -> DecisionPrincipalKey {
    DecisionPrincipalKey::of(&principal_of(PrincipalKind::RuntimeHost, "host"))
        .expect("principal key")
}

/// The decided party answers as current.
struct CurrentApprover;

impl ConsentEligibility for CurrentApprover {
    fn check_current(&self) -> Result<(), ConsentIneligible> {
        Ok(())
    }
}

impl DecisionApproverCurrentness for CurrentApprover {
    fn approver_answer(&self, _decision: &StoredDecision) -> ConsentEligibilityAnswer {
        ConsentEligibilityAnswer::Eligible(Arc::new(CurrentApprover))
    }
}

/// The notices a host was handed, each admitted to its session.
#[derive(Default)]
struct RecordedNotices(std::sync::Mutex<Vec<ToolGrantRequestNotice>>);

impl RecordedNotices {
    fn outcomes(&self) -> Vec<(DecisionId, ToolGrantRequestOutcome)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|notice| (notice.decision_id.clone(), notice.outcome.clone()))
            .collect()
    }
}

#[async_trait::async_trait]
impl ToolGrantRequestNotices for RecordedNotices {
    async fn deliver(
        &self,
        notice: &ToolGrantRequestNotice,
    ) -> Option<ApprovalConsentDeliveryState> {
        self.0.lock().unwrap().push(notice.clone());
        let ToolGrantSubject::Session { session_id } = &notice.subject else {
            return None;
        };
        Some(ApprovalConsentDeliveryState::Admitted {
            session_id: session_id.clone(),
            input_id: format!("notice:{}", notice.decision_id),
        })
    }
}

/// The run each subject runs now, as the host sees it: a session's own, or
/// the run of the session a member identity's member holds; the member
/// identities that ended; and the life each member identity lives.
#[derive(Default)]
struct HostRuns {
    runs: std::sync::Mutex<BTreeMap<String, RunId>>,
    ended: std::sync::Mutex<BTreeSet<String>>,
    unknown: std::sync::Mutex<BTreeSet<String>>,
    lives: std::sync::Mutex<BTreeMap<String, ToolGrantSubjectLife>>,
}

impl HostRuns {
    fn set(&self, session_id: &SessionId, run_id: Option<RunId>) {
        self.set_subject(&ToolGrantSubject::session(session_id.clone()), run_id);
    }

    /// The life `subject` lives now, as its host names it.
    fn set_life(&self, subject: &ToolGrantSubject, life: &str) {
        self.lives.lock().unwrap().insert(
            subject.key().as_str().to_owned(),
            ToolGrantSubjectLife::new(life),
        );
    }

    fn set_subject(&self, subject: &ToolGrantSubject, run_id: Option<RunId>) {
        let key = subject.key().as_str().to_owned();
        let mut runs = self.runs.lock().unwrap();
        match run_id {
            Some(run_id) => runs.insert(key, run_id),
            None => runs.remove(&key),
        };
    }

    /// Whether the host cannot tell what `subject` is now.
    fn set_unknown(&self, subject: &ToolGrantSubject, unknown: bool) {
        let key = subject.key().as_str().to_owned();
        let mut set = self.unknown.lock().unwrap();
        if unknown {
            set.insert(key);
        } else {
            set.remove(&key);
        }
    }

    /// `subject`'s identity ended: its member retired, its entry ended, or
    /// its mob was reset or replaced.
    fn end_subject(&self, subject: &ToolGrantSubject) {
        self.ended
            .lock()
            .unwrap()
            .insert(subject.key().as_str().to_owned());
    }
}

#[async_trait::async_trait]
impl ToolGrantSubjectObserver for HostRuns {
    async fn presence(&self, subject: &ToolGrantSubject) -> ToolGrantSubjectPresence {
        let key = subject.key().as_str().to_owned();
        if self.unknown.lock().unwrap().contains(&key) {
            return ToolGrantSubjectPresence::Unknown;
        }
        if self.ended.lock().unwrap().contains(&key) {
            return ToolGrantSubjectPresence::Ended;
        }
        ToolGrantSubjectPresence::Held {
            current_run: self.runs.lock().unwrap().get(&key).cloned(),
            life: self.lives.lock().unwrap().get(&key).cloned(),
        }
    }

    async fn life(&self, subject: &ToolGrantSubject) -> Option<ToolGrantSubjectLife> {
        self.lives
            .lock()
            .unwrap()
            .get(subject.key().as_str())
            .cloned()
    }
}

/// A grant service and a decision owner over one clock, with the
/// `tool_grant.issue` executor a host registers.
struct RequestRig {
    clock: Arc<FakeClock>,
    grants: Arc<ToolGrantService>,
    decisions: DurableDecisionService,
    notices: Arc<RecordedNotices>,
    runs: Arc<HostRuns>,
    executor: Arc<ToolGrantIssueExecutor>,
}

/// A request lasts ten minutes from its issuance.
const REQUESTED_FOR: Duration = Duration::from_mins(10);

impl RequestRig {
    fn new(durable: &Durable) -> Self {
        let clock = FakeClock::at(T0);
        let grants = Arc::new(ToolGrantService::new(durable.open()));
        grants.set_clock(Arc::clone(&clock) as Arc<dyn ToolGrantClock>);
        let decisions = DurableDecisionService::with_clock(
            Arc::new(InMemoryDecisionStore::new()),
            Arc::clone(&clock) as Arc<dyn DecisionClock>,
        );
        let notices = Arc::new(RecordedNotices::default());
        let runs = Arc::new(HostRuns::default());
        let executor = Arc::new(
            ToolGrantIssueExecutor::new(
                Arc::clone(&grants),
                Arc::clone(&runs) as Arc<dyn ToolGrantSubjectObserver>,
                Arc::clone(&notices) as Arc<dyn ToolGrantRequestNotices>,
            )
            .expect("the executor"),
        );
        Self {
            clock,
            grants,
            decisions,
            notices,
            runs,
            executor,
        }
    }

    /// A host's request for `session`'s `deploy`, for ten minutes.
    fn request(
        &self,
        session_id: &SessionId,
        request_id: &str,
        run_scope: Option<RunId>,
    ) -> StoredDecision {
        self.request_for(
            ToolGrantSubject::session(session_id.clone()),
            request_id,
            run_scope,
        )
    }

    /// A host's request for `subject`'s `deploy`, for ten minutes, made in
    /// the life the host names for `subject` now.
    fn request_for(
        &self,
        subject: ToolGrantSubject,
        request_id: &str,
        run_scope: Option<RunId>,
    ) -> StoredDecision {
        self.request_for_duration(subject, request_id, run_scope, REQUESTED_FOR)
    }

    fn request_for_duration(
        &self,
        subject: ToolGrantSubject,
        request_id: &str,
        run_scope: Option<RunId>,
        duration: Duration,
    ) -> StoredDecision {
        let subject_life = self
            .runs
            .lives
            .lock()
            .unwrap()
            .get(subject.key().as_str())
            .cloned();
        hold_tool_grant_request(
            &self.decisions,
            &ToolGrantRequestPolicy::default(),
            self.grants.policy().max_lifetime_ms(),
            self.clock.0.load(Ordering::SeqCst),
            ToolGrantIssueRequest {
                subject,
                target: ToolGrantTarget::Tool {
                    name: ToolName::from("deploy"),
                },
                duration,
                run_scope,
                reason: Some("ship the fix".to_owned()),
                origin: ToolGrantRequestOrigin::Host {
                    request_id: request_id.to_owned(),
                },
                requester: host_requester(),
                subject_life,
            },
        )
        .expect("hold the request")
    }

    /// Present `decision` to its approver and decide it as a person.
    fn decide(&self, decision: &StoredDecision, approve: bool) -> StoredDecision {
        let now_ms = self.clock.0.load(Ordering::SeqCst);
        let rendering = &decision.descriptor.rendering;
        self.decisions
            .present(
                &decision.decision_id,
                &PresentationRecord::complete(
                    PresentationAudience::Approver {
                        approver_id: decision.descriptor.approver_id.clone(),
                    },
                    rendering,
                    None,
                    DecisionReference::new("console").expect("reference"),
                    DecisionReference::new("message-1").expect("reference"),
                    now_ms,
                ),
            )
            .expect("present");
        let decided = AttestedDecision::new(
            AuthenticatedApprover::new(
                principal_of(PrincipalKind::Human, "alice"),
                ApprovalAssurance::PersonAuthenticated,
            )
            .expect("authenticated human"),
            DecisionIngress::new("console").expect("ingress"),
            DecisionReference::new("event-1").expect("reference"),
            now_ms,
            decision.descriptor.approver_id.clone(),
            rendering.subject_digest(),
            approve,
        )
        .expect("attested decision");
        self.decisions
            .decide(&decision.decision_id, &decided, &CurrentApprover)
            .expect("decide")
    }

    /// One pass of an executor loop that registers the request executor.
    async fn pass(&self) -> DecisionExecutorPass {
        let executor: Arc<dyn DecisionExecutor> = self.executor.clone();
        let mut executors = DecisionExecutorLoop::start(
            self.decisions.clone(),
            [executor],
            Arc::new(CurrentApprover),
        )
        .expect("start the loop");
        executors.pass().await
    }
}

fn outcome_of(pass: &DecisionExecutorPass, decision_id: &DecisionId) -> Vec<DecisionPassOutcome> {
    pass.outcomes
        .iter()
        .filter(|(id, _)| id == decision_id)
        .map(|(_, outcome)| outcome.clone())
        .collect()
}

#[tokio::test]
async fn a_request_holds_a_decision_and_issues_nothing_until_approved() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());

        let held = rig.request(&session_id, "ask-1", None);
        assert_eq!(
            held.descriptor.kind.as_str(),
            TOOL_GRANT_ISSUE_KIND,
            "{backend:?}"
        );
        assert_eq!(held.state.phase, DecisionPhase::Open, "{backend:?}");
        assert_eq!(
            held.descriptor.approver_id.as_str(),
            "operator",
            "{backend:?}"
        );
        assert_eq!(held.descriptor.requester, host_requester(), "{backend:?}");
        assert_eq!(held.descriptor.reviewer, None, "{backend:?}");
        assert_eq!(
            held.descriptor.deadline_at_ms,
            T0 + 3_600_000,
            "{backend:?}"
        );
        let body = ToolGrantIssueBody::of(&held).expect("the held body");
        assert_eq!(body.subject, subject, "{backend:?}");
        assert_eq!(body.duration_ms, 600_000, "{backend:?}");
        assert_eq!(body.reason.as_deref(), Some("ship the fix"), "{backend:?}");

        // The same host ask again is another request; the same one answers
        // the decision it held.
        let replayed = rig.request(&session_id, "ask-1", None);
        assert_eq!(replayed.decision_id, held.decision_id, "{backend:?}");

        let pass = rig.pass().await;
        assert!(outcome_of(&pass, &held.decision_id).is_empty(), "{pass:?}");
        assert!(
            rig.grants.list(&subject).await.unwrap().grants.is_empty(),
            "{backend:?}: nothing is issued before a person approves"
        );
        assert!(
            rig.grants.issued_for(&held).await.unwrap().is_none(),
            "{backend:?}"
        );
        let requests = tool_grant_requests_of(&rig.decisions, &subject, None).unwrap();
        assert_eq!(
            requests
                .iter()
                .map(|(decision, _)| decision.decision_id.clone())
                .collect::<Vec<_>>(),
            vec![held.decision_id.clone()],
            "{backend:?}: the list projects the open request"
        );
        assert!(rig.notices.outcomes().is_empty(), "{backend:?}");
    }
}

#[tokio::test]
async fn an_approved_request_issues_one_grant_with_the_decision_as_issuer() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let held = rig.request(&session_id, "ask-1", None);
        rig.clock.set(T0 + 5_000);
        assert_eq!(rig.decide(&held, true).state.phase, DecisionPhase::Approved);

        rig.clock.set(T0 + 10_000);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &held.decision_id),
            vec![DecisionPassOutcome::Executed],
            "{backend:?}: {pass:?}"
        );
        let grant = rig
            .grants
            .issued_for(&held)
            .await
            .unwrap()
            .expect("the approved grant");
        assert_eq!(
            grant.record.grant_id,
            ToolGrantId::approved(&held.decision_id)
        );
        assert_eq!(
            grant.record.issuer,
            ToolGrantIssuer::Approval {
                approval_id: held.decision_id.to_string()
            }
        );
        assert_eq!(grant.record.subject, subject);
        assert_eq!(grant.record.reason.as_deref(), Some("ship the fix"));
        assert_eq!(grant.status, ToolGrantStatus::Active);
        assert_eq!(
            grant.issued_at_ms,
            T0 + 10_000,
            "the window starts at execution"
        );
        assert_eq!(grant.expires_at_ms, T0 + 10_000 + 600_000);
        assert_eq!(grant.run_scope, None);
        assert_eq!(rig.grants.list(&subject).await.unwrap().grants.len(), 1);
        assert_eq!(
            rig.decisions.get(&held.decision_id).unwrap().state.phase,
            DecisionPhase::Executed
        );
        // The approved grant's id parses back.
        assert_eq!(
            ToolGrantId::parse(&grant.record.grant_id.to_string()).unwrap(),
            grant.record.grant_id
        );

        // The next pass owes the request's notice: granted.
        rig.pass().await;
        assert_eq!(
            rig.notices.outcomes(),
            vec![(
                held.decision_id.clone(),
                ToolGrantRequestOutcome::Granted {
                    grant_id: grant.record.grant_id.clone()
                }
            )],
            "{backend:?}"
        );
    }
}

#[tokio::test]
async fn a_lost_grant_acknowledgement_settles_from_the_row_even_after_the_deadline() {
    let durable = Durable::new(Backend::Memory);
    let rig = RequestRig::new(&durable);
    let session_id = SessionId::new();
    let held = rig.request(&session_id, "lost-ack", None);
    rig.decide(&held, true);

    durable.memory.lose_tool_grant_insert_ack_for_test();
    rig.pass().await;
    let outstanding = rig.decisions.get(&held.decision_id).unwrap();
    assert!(outstanding.state.permit_issued);
    assert_eq!(outstanding.state.phase, DecisionPhase::Approved);
    assert_eq!(audit_events(&durable.memory, &session_id).await.len(), 1);

    // Neither a failed settlement read nor the deadline proves absence.
    rig.clock.set(held.descriptor.deadline_at_ms);
    durable
        .memory
        .fail_tool_grant_store_for_test(Some("offline"));
    rig.pass().await;
    assert!(
        rig.decisions
            .get(&held.decision_id)
            .unwrap()
            .state
            .permit_issued
    );
    assert!(rig.notices.outcomes().is_empty());

    durable.memory.fail_tool_grant_store_for_test(None);
    let pass = rig.pass().await;
    assert_eq!(
        outcome_of(&pass, &held.decision_id),
        vec![DecisionPassOutcome::SettledExecuted]
    );
    assert_eq!(
        rig.decisions.get(&held.decision_id).unwrap().state.phase,
        DecisionPhase::Executed
    );
    assert_eq!(audit_events(&durable.memory, &session_id).await.len(), 1);
}

#[test]
fn a_dropped_sqlite_grant_insert_cannot_land_after_settlement_proves_absence() {
    let durable = Durable::new(Backend::Sqlite);
    let rig = RequestRig::new(&durable);
    let session_id = SessionId::new();
    let held = rig.request(&session_id, "queued-insert", None);
    rig.decide(&held, true);

    // Occupy the sole blocking worker. The first poll of this pass queues
    // the insert, then dropping the pass leaves an outstanding permit.
    let writer = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let (release, wait) = std::sync::mpsc::channel();
    let blocker = writer.spawn_blocking(move || wait.recv_timeout(Duration::from_secs(30)));
    writer.block_on(async {
        tokio::select! {
            biased;
            pass = rig.pass() => panic!("the insert did not queue: {pass:?}"),
            () = std::future::ready(()) => {}
        }
    });
    assert!(
        rig.decisions
            .get(&held.decision_id)
            .unwrap()
            .state
            .permit_issued
    );

    // A different blocking pool can settle before the queued worker runs.
    // At the deadline, release ends the request so there can be no retry.
    let reader = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rig.clock.set(held.descriptor.deadline_at_ms);
    let pass = reader.block_on(rig.pass());
    assert_eq!(
        outcome_of(&pass, &held.decision_id),
        vec![DecisionPassOutcome::SettledReleased]
    );
    assert_eq!(
        rig.decisions.get(&held.decision_id).unwrap().state.phase,
        DecisionPhase::Expired
    );

    release.send(()).unwrap();
    writer.block_on(blocker).unwrap().unwrap();
    // Drain the single worker past the queued insert, then reopen the file.
    writer.block_on(writer.spawn_blocking(|| ())).unwrap();
    reader.block_on(async {
        let reopened = durable.open();
        let grants = ToolGrantService::new(Arc::clone(&reopened));
        assert!(grants.issued_for(&held).await.unwrap().is_none());
        assert!(
            audit_events(reopened.as_ref(), &session_id)
                .await
                .is_empty()
        );
    });
}

#[tokio::test]
async fn a_shared_grant_store_certifies_only_the_exact_approved_terms() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let first = RequestRig::new(&durable);
        let member = member_subject();
        first.runs.set_life(&member, "life-1");
        let original = first.request_for(member.clone(), "shared", None);
        first.decide(&original, true);
        first.pass().await;
        let grant = first.grants.issued_for(&original).await.unwrap().unwrap();
        assert!(grant.issued_for(&original).unwrap());

        // Only the grant store is shared. Each new decision store can hold
        // its own terms for this same subject, target and request ID.
        for (life, run, duration) in [
            ("life-2", None, REQUESTED_FOR),
            ("life-1", Some(RunId::new()), REQUESTED_FOR),
            ("life-1", None, Duration::from_mins(1)),
        ] {
            let other = RequestRig::new(&durable);
            other.runs.set_life(&member, life);
            other.runs.set_subject(&member, run.clone());
            let held = other.request_for_duration(member.clone(), "shared", run, duration);
            assert_eq!(held.decision_id, original.decision_id);
            assert_ne!(
                held.descriptor.request_digest,
                original.descriptor.request_digest
            );
            assert!(!grant.issued_for(&held).unwrap());
            assert!(other.grants.issued_for(&held).await.unwrap().is_none());

            // Recovery must not settle as executed. A fresh attempt must
            // refuse the occupied ID rather than adopt a different grant.
            let approved = other.decide(&held, true);
            let permit = other
                .decisions
                .authorize_execution(
                    &held.decision_id,
                    &approved.descriptor.operation_id,
                    &approved.descriptor.request_digest,
                    &ConsentEligibilityAnswer::Eligible(Arc::new(CurrentApprover)),
                )
                .unwrap();
            drop(permit);
            let pass = other.pass().await;
            assert_eq!(
                outcome_of(&pass, &held.decision_id),
                vec![
                    DecisionPassOutcome::SettledReleased,
                    DecisionPassOutcome::ExecutionRefused,
                ]
            );
            let refused = other.decisions.get(&held.decision_id).unwrap();
            assert_eq!(
                refused.execution_refusal.unwrap().as_str(),
                "grant_id_taken"
            );

            let mut torn = original.clone();
            torn.descriptor.request = held.descriptor.request;
            assert!(grant.issued_for(&torn).is_err());
        }

        // Projection through a lifecycle change keeps the original receipt.
        first
            .grants
            .revoke(&grant.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        let reopened = ToolGrantService::new(durable.open());
        let ended = reopened.issued_for(&original).await.unwrap().unwrap();
        assert_eq!(ended.status, ToolGrantStatus::Revoked);
    }
}

#[tokio::test]
async fn a_grant_without_a_retained_digest_remains_readable_but_cannot_settle_a_permit() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let first = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let original = first.request(&session_id, "legacy", None);
        first.decide(&original, true);
        first.pass().await;
        let grant = first.grants.issued_for(&original).await.unwrap().unwrap();

        // Recreate the pre-binding durable format exactly.
        let store = durable.open();
        let id = grant.record.grant_id.to_string();
        let bytes = store.load_tool_grant(&id).await.unwrap().unwrap();
        let mut legacy: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("approval_request_digest")
            .unwrap();
        assert!(
            store
                .compare_and_put_tool_grant(
                    &id,
                    grant.record.subject.key().as_str(),
                    &bytes,
                    &serde_json::to_vec(&legacy).unwrap(),
                    &[],
                )
                .await
                .unwrap()
        );

        let later = RequestRig::new(&durable);
        let listed = later.grants.list(&grant.record.subject).await.unwrap();
        assert!(listed.unreadable.is_empty());
        assert_eq!(listed.grants[0].status, ToolGrantStatus::Active);
        let held = later.request(&session_id, "legacy", None);
        assert!(matches!(
            listed.grants[0].issued_for(&held),
            Err(ToolGrantServiceError::ApprovalBinding { .. })
        ));
        later.decide(&held, true);
        later.pass().await;
        assert!(later.executor.committed(&held).await.is_err());
        later.pass().await;
        let pending = later.decisions.get(&held.decision_id).unwrap();
        assert_eq!(pending.state.phase, DecisionPhase::Approved);
        assert!(pending.state.permit_issued);
        assert_eq!(audit_events(store.as_ref(), &session_id).await.len(), 1);
    }
}

#[tokio::test]
async fn a_replayed_execution_meets_the_derived_id_and_settles_executed() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let held = rig.request(&session_id, "ask-1", None);
        rig.decide(&held, true);

        // An earlier executor committed the grant and stopped before its
        // execution was recorded: the permit stays outstanding.
        let approved = rig.decisions.get(&held.decision_id).unwrap();
        let permit = rig
            .decisions
            .authorize_execution(
                &held.decision_id,
                &approved.descriptor.operation_id,
                &approved.descriptor.request_digest,
                &ConsentEligibilityAnswer::Eligible(Arc::new(CurrentApprover)),
            )
            .expect("permit");
        assert_eq!(
            rig.executor.execute(&approved, &permit).await,
            DecisionExecution::Committed
        );
        // A replay under the same permit meets the issued grant.
        assert_eq!(
            rig.executor.execute(&approved, &permit).await,
            DecisionExecution::Committed
        );
        assert_eq!(rig.grants.list(&subject).await.unwrap().grants.len(), 1);
        // The executor stops here: the permit stays outstanding in the store.
        drop(permit);

        // The next pass settles the outstanding permit from the grant it
        // finds and issues nothing more.
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &held.decision_id),
            vec![DecisionPassOutcome::SettledExecuted],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(rig.grants.list(&subject).await.unwrap().grants.len(), 1);
        assert_eq!(
            rig.decisions.get(&held.decision_id).unwrap().state.phase,
            DecisionPhase::Executed
        );
    }
}

#[tokio::test]
async fn a_rejected_or_expired_request_issues_nothing_and_lists_declined() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let rejected = rig.request(&session_id, "ask-1", None);
        let expiring = rig.request(&session_id, "ask-2", None);
        assert_ne!(rejected.decision_id, expiring.decision_id);
        assert_eq!(
            rig.decide(&rejected, false).state.phase,
            DecisionPhase::Rejected
        );

        // The request's deadline passes undecided.
        rig.clock.set(T0 + 3_600_000);
        let pass = rig.pass().await;
        assert!(
            outcome_of(&pass, &expiring.decision_id).contains(&DecisionPassOutcome::Expired),
            "{backend:?}: {pass:?}"
        );
        rig.pass().await;

        assert!(rig.grants.list(&subject).await.unwrap().grants.is_empty());
        assert!(
            tool_grant_requests_of(&rig.decisions, &subject, None)
                .unwrap()
                .is_empty(),
            "{backend:?}: no request is open"
        );
        let mut declined = tool_grant_requests_of(&rig.decisions, &subject, Some(T0))
            .unwrap()
            .into_iter()
            .map(|(decision, _)| (decision.decision_id, decision.state.phase))
            .collect::<Vec<_>>();
        declined.sort_by(|left, right| left.0.cmp(&right.0));
        let mut expected = vec![
            (rejected.decision_id.clone(), DecisionPhase::Rejected),
            (expiring.decision_id.clone(), DecisionPhase::Expired),
        ];
        expected.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(declined, expected, "{backend:?}");
        let mut notices = rig.notices.outcomes();
        notices.sort_by(|left, right| left.0.cmp(&right.0));
        let mut expected = vec![
            (
                rejected.decision_id.clone(),
                ToolGrantRequestOutcome::Rejected,
            ),
            (
                expiring.decision_id.clone(),
                ToolGrantRequestOutcome::Expired,
            ),
        ];
        expected.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(notices, expected, "{backend:?}");
    }
}

#[tokio::test]
async fn a_tool_grant_request_with_a_review_stage_is_refused() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        // A host's hold of a tool grant request with a review stage is
        // refused at the hold: a tool grant is decided by people only, so no
        // reviewer's allow can approve it.
        let body = ToolGrantIssueBody {
            body: TOOL_GRANT_ISSUE_BODY.to_owned(),
            subject: subject.clone(),
            target: ToolGrantTarget::Tool {
                name: ToolName::from("deploy"),
            },
            duration_ms: 600_000,
            run_scope: None,
            reason: None,
            origin: ToolGrantRequestOrigin::Host {
                request_id: "ask-1".to_owned(),
            },
            subject_life: None,
        };
        let text = serde_json::to_string(&body).unwrap();
        let rendering = DecisionRendering::new("Grant deploy for 10 min.").unwrap();
        let kind = DecisionKind::new(TOOL_GRANT_ISSUE_KIND).unwrap();
        let subject_key =
            DecisionSubjectKey::new(format!("{}/tool:deploy/host:ask-1", subject.key())).unwrap();
        let decision_id = DecisionId::derive(&kind, &subject_key);
        let reviewer = principal_of(PrincipalKind::SharedAgent, "reviewer");
        let refused = rig
            .decisions
            .hold(
                DecisionHoldRequest::new(
                    kind,
                    subject_key,
                    DecisionOperationId::new(format!(
                        "tool_grant:{}",
                        ToolGrantId::approved(&decision_id)
                    ))
                    .unwrap(),
                    Sha256Digest::of(text.as_bytes()),
                    DecisionRequestBody::new(
                        serde_json::value::RawValue::from_string(text.clone()).unwrap(),
                    )
                    .unwrap(),
                    host_requester(),
                    ApproverId::new("operator").unwrap(),
                    T0 + 3_600_000,
                    rendering,
                    DecisionRenderer::new(TOOL_GRANT_ISSUE_RENDERER).unwrap(),
                )
                .with_reviewer(DecisionPrincipalKey::of(&reviewer).unwrap()),
                true,
            )
            .expect_err("a tool grant is decided by people only");
        assert!(
            matches!(
                &refused,
                DecisionError::Invalid(DecisionContractError::ReviewStageNotAllowed { kind })
                    if kind.as_str() == TOOL_GRANT_ISSUE_KIND
            ),
            "{backend:?}: {refused:?}"
        );
        // Nothing was held, and no grant was issued.
        assert!(
            matches!(
                rig.decisions.get(&decision_id),
                Err(DecisionError::NotFound(_))
            ),
            "{backend:?}: the refused request holds no decision"
        );
        assert!(rig.grants.list(&subject).await.unwrap().grants.is_empty());
    }
}

#[tokio::test]
async fn a_current_run_request_approved_after_its_run_ended_is_closed_run_ended() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let first_run = RunId::new();
        let second_run = RunId::new();
        rig.runs.set(&session_id, Some(first_run.clone()));
        let late = rig.request(&session_id, "ask-1", Some(first_run.clone()));
        rig.decide(&late, true);

        // The run ends and the session runs another before the execution.
        rig.runs.set(&session_id, Some(second_run.clone()));
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &late.decision_id),
            vec![DecisionPassOutcome::ExecutionRefused],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(
            rig.decisions
                .get(&late.decision_id)
                .unwrap()
                .execution_refusal
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("run_ended")
        );
        assert!(rig.grants.list(&subject).await.unwrap().grants.is_empty());
        rig.pass().await;
        assert_eq!(
            rig.notices.outcomes(),
            vec![(
                late.decision_id.clone(),
                ToolGrantRequestOutcome::Refused {
                    reason: "run_ended".to_owned()
                }
            )],
            "{backend:?}"
        );

        // A request approved while its run still runs issues the grant,
        // scoped to that run.
        let timely = rig.request(&session_id, "ask-2", Some(second_run.clone()));
        rig.decide(&timely, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &timely.decision_id),
            vec![DecisionPassOutcome::Executed],
            "{backend:?}: {pass:?}"
        );
        let grant = rig
            .grants
            .issued_for(&timely)
            .await
            .unwrap()
            .expect("the run-scoped grant");
        assert_eq!(grant.run_scope, Some(second_run));
    }
}

/// A `current_run` request to a member identity names the run of the
/// session its member holds. A person's approval issues it while the member
/// still runs that run, scoped to it, and the member's end of the run ends
/// it; a request approved after its member's run ended is closed
/// `run_ended`.
#[tokio::test]
async fn an_identity_current_run_request_issues_for_its_members_run() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let member = member_subject();
        let member_session = SessionId::new();
        let first_run = RunId::new();
        let second_run = RunId::new();
        rig.runs.set_subject(&member, Some(first_run.clone()));
        let timely = rig.request_for(member.clone(), "ask-1", Some(first_run.clone()));
        rig.decide(&timely, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &timely.decision_id),
            vec![DecisionPassOutcome::Executed],
            "{backend:?}: {pass:?}"
        );
        let grant = rig
            .grants
            .issued_for(&timely)
            .await
            .unwrap()
            .expect("the identity's run-scoped grant");
        assert_eq!(grant.record.subject, member, "{backend:?}");
        assert_eq!(grant.run_scope, Some(first_run.clone()), "{backend:?}");

        // The member's build ends the run for both its subjects.
        rig.grants
            .end_run(
                &[
                    member.key(),
                    ToolGrantSubject::session(member_session).key(),
                ],
                &first_run,
                ToolGrantExpiryDriver::Run,
            )
            .await
            .expect("end the member's run");
        let listed = rig.grants.list(&member).await.unwrap().grants;
        assert_eq!(listed.len(), 1, "{backend:?}: {listed:?}");
        assert_eq!(listed[0].status, ToolGrantStatus::RunEnded, "{backend:?}");

        // The member runs another run before a later approval executes.
        rig.runs.set_subject(&member, Some(second_run));
        let late = rig.request_for(member.clone(), "ask-2", Some(first_run));
        rig.decide(&late, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &late.decision_id),
            vec![DecisionPassOutcome::ExecutionRefused],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(
            rig.decisions
                .get(&late.decision_id)
                .unwrap()
                .execution_refusal
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("run_ended"),
            "{backend:?}"
        );
    }
}

/// An approved request to a member identity that ended before its approval
/// executed (its member retired, its entry ended, or its mob was reset or
/// replaced) issues nothing: the execution is refused `subject_ended`, so a
/// later member of the name never holds a grant asked for an earlier one.
#[tokio::test]
async fn an_approved_request_to_an_ended_identity_issues_nothing() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let member = member_subject();
        let held = rig.request_for(member.clone(), "ask-1", None);
        rig.runs.end_subject(&member);
        rig.decide(&held, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &held.decision_id),
            vec![DecisionPassOutcome::ExecutionRefused],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(
            rig.decisions
                .get(&held.decision_id)
                .unwrap()
                .execution_refusal
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("subject_ended"),
            "{backend:?}"
        );
        assert!(
            rig.grants.issued_for(&held).await.unwrap().is_none(),
            "{backend:?}: nothing is issued to an ended identity"
        );
    }
}

/// A request records the life of its member identity it was made in. An
/// approval executed while the identity lives another life (its member
/// retired and a new member took the name) issues nothing: the execution is
/// refused `subject_ended`, and the notice names the life the request was
/// made in. An approval executed in the request's own life issues the grant.
#[tokio::test]
async fn an_approval_executed_in_another_life_of_the_identity_issues_nothing() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let member = member_subject();
        rig.runs.set_life(&member, "0.0");
        let earlier = rig.request_for(member.clone(), "ask-earlier", None);
        assert_eq!(
            ToolGrantIssueBody::of(&earlier).unwrap().subject_life,
            Some(ToolGrantSubjectLife::new("0.0")),
            "{backend:?}: the body records the life the request was made in"
        );

        // The identity's life ends and a new member takes the name.
        rig.runs.set_life(&member, "0.1");
        let later = rig.request_for(member.clone(), "ask-later", None);
        rig.decide(&earlier, true);
        rig.decide(&later, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &earlier.decision_id),
            vec![DecisionPassOutcome::ExecutionRefused],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(
            rig.decisions
                .get(&earlier.decision_id)
                .unwrap()
                .execution_refusal
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("subject_ended"),
            "{backend:?}"
        );
        assert!(
            rig.grants.issued_for(&earlier).await.unwrap().is_none(),
            "{backend:?}: nothing is issued to a later life"
        );
        assert!(
            rig.grants.issued_for(&later).await.unwrap().is_some(),
            "{backend:?}: the request of the life the identity lives issues"
        );

        // The next pass owes the requests' notices.
        rig.pass().await;
        let notices = rig.notices.0.lock().unwrap().clone();
        let earlier_notice = notices
            .iter()
            .find(|notice| notice.decision_id == earlier.decision_id)
            .expect("the earlier request's notice");
        assert_eq!(
            earlier_notice.outcome,
            ToolGrantRequestOutcome::Refused {
                reason: "subject_ended".to_owned()
            },
            "{backend:?}"
        );
        assert_eq!(
            earlier_notice.subject_life,
            Some(ToolGrantSubjectLife::new("0.0")),
            "{backend:?}: the notice names the life its request was made in"
        );
    }
}

/// An approved request whose subject the host cannot tell now (it cannot
/// read its record of the mob or the roster) issues nothing: the execution
/// is refused `subject_unknown`, fail closed, and a later pass, once the
/// host can tell again, issues nothing either.
#[tokio::test]
async fn an_approved_request_whose_subject_the_host_cannot_tell_issues_nothing() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let member = member_subject();
        let held = rig.request_for(member.clone(), "ask-1", None);
        rig.runs.set_unknown(&member, true);
        rig.decide(&held, true);
        let pass = rig.pass().await;
        assert_eq!(
            outcome_of(&pass, &held.decision_id),
            vec![DecisionPassOutcome::ExecutionRefused],
            "{backend:?}: {pass:?}"
        );
        assert_eq!(
            rig.decisions
                .get(&held.decision_id)
                .unwrap()
                .execution_refusal
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("subject_unknown"),
            "{backend:?}"
        );
        rig.runs.set_unknown(&member, false);
        rig.pass().await;
        assert!(
            rig.grants.issued_for(&held).await.unwrap().is_none(),
            "{backend:?}: never issued, even once the host can tell again"
        );
    }
}

/// The principal a host names an agent's requests by.
fn agent_requester() -> DecisionPrincipalKey {
    DecisionPrincipalKey::of(&principal_of(PrincipalKind::PersonalAgent, "agent"))
        .expect("principal key")
}

/// An agent's request through its session's grant seam holds a
/// `tool_grant.issue` decision whose requester is the principal the host
/// names its agents by, for the host's approver, about the agent's own
/// session: the agent names neither. Its run and tool call are the request's
/// key, so a replayed call answers the decision it held. A runtime whose host
/// configured no requests takes none.
#[tokio::test]
async fn an_agent_held_request_names_the_agent_as_requester() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(
            bindings
                .tool_grants()
                .expect("the runtime carries the session's grants"),
        );
        let target = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let run_id = RunId::new();
        let ask = |call_id: &'static str| ToolGrantAgentRequest {
            target: &target,
            duration: REQUESTED_FOR,
            reason: Some("rotate the logs"),
            run_id: &run_id,
            call_id,
        };

        assert_eq!(
            grants.request_grant(ask("call-1")).await,
            Err(ToolGrantAgentRequestRefusal::NotTaken),
            "{backend:?}: no host configured"
        );

        let decisions = DurableDecisionService::with_clock(
            Arc::new(InMemoryDecisionStore::new()),
            Arc::clone(&clock) as Arc<dyn DecisionClock>,
        );
        machine.set_tool_grant_request_host(Some(ToolGrantRequestHost {
            decisions: decisions.clone(),
            policy: ToolGrantRequestPolicy::default(),
            requester: agent_requester(),
            subjects: None,
        }));

        let receipt = grants
            .request_grant(ask("call-1"))
            .await
            .expect("the request is held");
        let held = decisions.get(&receipt.decision_id).expect("the decision");
        assert_eq!(held.descriptor.kind.as_str(), TOOL_GRANT_ISSUE_KIND);
        assert_eq!(held.descriptor.requester, agent_requester(), "{backend:?}");
        assert_eq!(held.descriptor.approver_id.as_str(), "operator");
        assert_eq!(held.state.phase, DecisionPhase::Open);
        assert_eq!(receipt.phase, DecisionPhase::Open);
        assert_eq!(receipt.deadline_at_ms, held.descriptor.deadline_at_ms);
        assert_eq!(
            receipt.grant_id,
            ToolGrantId::approved(&receipt.decision_id),
            "{backend:?}"
        );
        let body = ToolGrantIssueBody::of(&held).expect("the held body");
        assert_eq!(body.subject, ToolGrantSubject::session(session_id.clone()));
        assert_eq!(body.target, target);
        assert_eq!(body.duration_ms, 600_000);
        assert_eq!(body.run_scope, None);
        assert_eq!(body.reason.as_deref(), Some("rotate the logs"));
        assert_eq!(
            body.origin,
            ToolGrantRequestOrigin::Agent {
                run_id: run_id.clone(),
                call_id: "call-1".to_owned(),
            }
        );

        // A replayed call answers the decision it held.
        let replayed = grants
            .request_grant(ask("call-1"))
            .await
            .expect("the replay answers");
        assert_eq!(replayed.decision_id, receipt.decision_id, "{backend:?}");
        assert!(
            machine
                .list_tool_grants(&ToolGrantSubject::session(session_id.clone()), None)
                .await
                .unwrap()
                .grants
                .is_empty(),
            "{backend:?}: nothing is issued"
        );
    }
}

/// An agent that asks again for a target its subject already has an open
/// or approved window request for is answered with that request, so the
/// approver's queue holds one request per target. Another target is another
/// request, and once the request ended a new call holds a new one.
#[tokio::test]
async fn an_agents_repeated_request_for_a_target_answers_its_open_request() {
    fn ask<'a>(
        target: &'a ToolGrantTarget,
        run_id: &'a RunId,
        call_id: &'a str,
    ) -> ToolGrantAgentRequest<'a> {
        ToolGrantAgentRequest {
            target,
            duration: REQUESTED_FOR,
            reason: Some("rotate the logs"),
            run_id,
            call_id,
        }
    }

    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(
            bindings
                .tool_grants()
                .expect("the runtime carries the session's grants"),
        );
        let decisions = DurableDecisionService::with_clock(
            Arc::new(InMemoryDecisionStore::new()),
            Arc::clone(&clock) as Arc<dyn DecisionClock>,
        );
        machine.set_tool_grant_request_host(Some(ToolGrantRequestHost {
            decisions: decisions.clone(),
            policy: ToolGrantRequestPolicy::default(),
            requester: agent_requester(),
            subjects: None,
        }));
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let deploy = ToolGrantTarget::Tool {
            name: ToolName::from("deploy"),
        };
        let run_id = RunId::new();

        let first = grants
            .request_grant(ask(&shell, &run_id, "call-1"))
            .await
            .expect("the request is held");
        let again = grants
            .request_grant(ask(&shell, &run_id, "call-2"))
            .await
            .expect("the second ask answers");
        assert_eq!(
            again.decision_id, first.decision_id,
            "{backend:?}: one open request per target"
        );
        let other = grants
            .request_grant(ask(&deploy, &run_id, "call-3"))
            .await
            .expect("another target");
        assert_ne!(
            other.decision_id, first.decision_id,
            "{backend:?}: another target is another request"
        );

        decisions
            .withdraw(
                &first.decision_id,
                &meerkat_runtime::decision::DecisionWithdrawer::Host,
            )
            .expect("the host withdraws the first request");
        let after = grants
            .request_grant(ask(&shell, &run_id, "call-4"))
            .await
            .expect("a new request");
        assert_ne!(
            after.decision_id, first.decision_id,
            "{backend:?}: an ended request is asked anew"
        );
        assert_eq!(after.phase, DecisionPhase::Open, "{backend:?}");
        let open = machine
            .list_tool_grant_requests(
                &decisions,
                &ToolGrantSubject::session(session_id.clone()),
                false,
            )
            .expect("the requests")
            .into_iter()
            .map(|(decision, _)| decision.decision_id)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            open,
            BTreeSet::from([other.decision_id.clone(), after.decision_id.clone()]),
            "{backend:?}: one open request for each target"
        );
    }
}

/// An agent's ask of `target` for ten minutes, from the call `call_id` of
/// the run `run_id`.
fn agent_ask<'a>(
    target: &'a ToolGrantTarget,
    run_id: &'a RunId,
    call_id: &'a str,
) -> ToolGrantAgentRequest<'a> {
    ToolGrantAgentRequest {
        target,
        duration: REQUESTED_FOR,
        reason: Some("rotate the logs"),
        run_id,
        call_id,
    }
}

/// A machine over `durable` at `clock` that takes its agents' grant
/// requests into a decision owner of its own, at the same clock.
fn machine_taking_requests(
    durable: &Durable,
    clock: &Arc<FakeClock>,
) -> (Arc<MeerkatMachine>, DurableDecisionService) {
    machine_taking_requests_seeing(durable, clock, None)
}

/// As [`machine_taking_requests`], its host seeing its subjects through
/// `subjects` (each request records its subject's life).
fn machine_taking_requests_seeing(
    durable: &Durable,
    clock: &Arc<FakeClock>,
    subjects: Option<Arc<dyn ToolGrantSubjectObserver>>,
) -> (Arc<MeerkatMachine>, DurableDecisionService) {
    let machine = durable.machine(clock);
    let decisions = DurableDecisionService::with_clock(
        Arc::new(InMemoryDecisionStore::new()),
        Arc::clone(clock) as Arc<dyn DecisionClock>,
    );
    machine.set_tool_grant_request_host(Some(ToolGrantRequestHost {
        decisions: decisions.clone(),
        policy: ToolGrantRequestPolicy::default(),
        requester: agent_requester(),
        subjects,
    }));
    (machine, decisions)
}

/// An agent that asks again after its open request's deadline passed, before
/// the host's executor recorded the expiry, holds a new request: the request
/// that ran out is not the answer.
#[tokio::test]
async fn an_ask_after_the_open_requests_deadline_holds_a_new_one() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let (machine, _decisions) = machine_taking_requests(&durable, &clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(bindings.tool_grants().expect("the session's grants"));
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let run_id = RunId::new();
        let first = grants
            .request_grant(agent_ask(&shell, &run_id, "call-1"))
            .await
            .expect("the request is held");
        clock.set(first.deadline_at_ms + 1);
        let again = grants
            .request_grant(agent_ask(&shell, &run_id, "call-2"))
            .await
            .expect("the second ask answers");
        assert_ne!(
            again.decision_id, first.decision_id,
            "{backend:?}: an ask after the open request ran out is answered with it ({:?})",
            again.phase
        );
        assert_eq!(again.phase, DecisionPhase::Open, "{backend:?}");
    }
}

/// An agent's ask is never answered with another subject's request: two
/// sessions asking for the same target each hold a request of their own.
#[tokio::test]
async fn an_agents_ask_never_joins_another_subjects_request() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let (machine, decisions) = machine_taking_requests(&durable, &clock);
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let session_a = SessionId::new();
        let session_b = SessionId::new();
        let bindings_a = machine
            .prepare_bindings(session_a.clone())
            .await
            .expect("bindings prepare");
        let bindings_b = machine
            .prepare_bindings(session_b.clone())
            .await
            .expect("bindings prepare");
        let grants_a = Arc::clone(bindings_a.tool_grants().expect("A's grants"));
        let grants_b = Arc::clone(bindings_b.tool_grants().expect("B's grants"));
        let run_id = RunId::new();

        let of_b = grants_b
            .request_grant(agent_ask(&shell, &run_id, "b-1"))
            .await
            .expect("B's request is held");
        let of_a = grants_a
            .request_grant(agent_ask(&shell, &run_id, "a-1"))
            .await
            .expect("A's request is held");
        assert_ne!(
            of_a.decision_id, of_b.decision_id,
            "{backend:?}: A's ask is answered with B's request"
        );
        for (receipt, session_id) in [(&of_a, &session_a), (&of_b, &session_b)] {
            let held = decisions.get(&receipt.decision_id).expect("the decision");
            let body = ToolGrantIssueBody::of(&held).expect("the body");
            assert_eq!(
                body.subject,
                ToolGrantSubject::session(session_id.clone()),
                "{backend:?}"
            );
        }
    }
}

/// An agent's ask is never answered with a run-scoped request of its
/// subject: a host's open request for one run's use of the target leaves the
/// agent's ask to hold a window request of its own.
#[tokio::test]
async fn an_agents_ask_never_joins_a_run_scoped_request() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let (machine, decisions) = machine_taking_requests(&durable, &clock);
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(bindings.tool_grants().expect("the session's grants"));
        let run_scoped = hold_tool_grant_request(
            &decisions,
            &ToolGrantRequestPolicy::default(),
            machine.tool_grant_service().policy().max_lifetime_ms(),
            T0,
            ToolGrantIssueRequest {
                subject: ToolGrantSubject::session(session_id.clone()),
                target: shell.clone(),
                duration: REQUESTED_FOR,
                run_scope: Some(RunId::new()),
                reason: None,
                origin: ToolGrantRequestOrigin::Host {
                    request_id: "host-run-scoped".to_owned(),
                },
                requester: host_requester(),
                subject_life: None,
            },
        )
        .expect("the host's run-scoped request is held");

        let asked = grants
            .request_grant(agent_ask(&shell, &RunId::new(), "call-1"))
            .await
            .expect("the agent's request is held");
        assert_ne!(
            asked.decision_id, run_scoped.decision_id,
            "{backend:?}: the agent's ask is answered with a run-scoped request"
        );
        let held = decisions.get(&asked.decision_id).expect("the decision");
        let body = ToolGrantIssueBody::of(&held).expect("the body");
        assert_eq!(body.run_scope, None, "{backend:?}: a window request");
    }
}

/// An agent's ask that joins its subject's open window request is answered
/// with that request's duration, which can differ from the one it asked, and
/// says it joined; an ask that holds its own request answers its own
/// duration.
#[tokio::test]
async fn an_ask_that_joins_a_request_answers_with_that_requests_duration() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let (machine, decisions) = machine_taking_requests(&durable, &clock);
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(bindings.tool_grants().expect("the session's grants"));
        let hosts = hold_tool_grant_request(
            &decisions,
            &ToolGrantRequestPolicy::default(),
            machine.tool_grant_service().policy().max_lifetime_ms(),
            T0,
            ToolGrantIssueRequest {
                subject: ToolGrantSubject::session(session_id.clone()),
                target: shell.clone(),
                duration: Duration::from_mins(1),
                run_scope: None,
                reason: Some("the host's own reason".to_owned()),
                origin: ToolGrantRequestOrigin::Host {
                    request_id: "host-window".to_owned(),
                },
                requester: host_requester(),
                subject_life: None,
            },
        )
        .expect("the host's window request is held");
        let run_id = RunId::new();

        let joined = grants
            .request_grant(agent_ask(&shell, &run_id, "call-1"))
            .await
            .expect("the ask answers");
        assert_eq!(joined.decision_id, hosts.decision_id, "{backend:?}");
        assert!(
            joined.joined,
            "{backend:?}: the ask joined the host's request"
        );
        assert_eq!(
            joined.duration_ms, 60_000,
            "{backend:?}: the joined request's duration, not the ten minutes asked"
        );

        let deploy = ToolGrantTarget::Tool {
            name: ToolName::from("deploy"),
        };
        let own = grants
            .request_grant(agent_ask(&deploy, &run_id, "call-2"))
            .await
            .expect("the request is held");
        assert!(!own.joined, "{backend:?}: a request of its own");
        assert_eq!(own.duration_ms, 600_000, "{backend:?}");
    }
}

/// A list shows a declined request only while its deadline is within the
/// grant policy's maximum lifetime of now: it reads the recent requests
/// through the store's phase and deadline index, never the whole decision
/// history. An open request is listed while it waits, and an older declined
/// decision stays readable as a decision.
#[tokio::test]
async fn a_declined_request_is_listed_only_within_the_grant_lifetime() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let rig = RequestRig::new(&durable);
        let machine = durable.machine(&rig.clock);
        let session_id = SessionId::new();
        let subject = ToolGrantSubject::session(session_id.clone());
        let rejected = rig.request(&session_id, "ask-1", None);
        rig.decide(&rejected, false);
        let deadline_ms = rejected.descriptor.deadline_at_ms;
        let lifetime_ms = machine.tool_grant_service().policy().max_lifetime_ms();
        let listed = |include_ended: bool| {
            machine
                .list_tool_grant_requests(&rig.decisions, &subject, include_ended)
                .expect("the requests")
                .into_iter()
                .map(|(decision, _)| decision.decision_id)
                .collect::<Vec<_>>()
        };

        rig.clock.set(deadline_ms + lifetime_ms);
        assert_eq!(
            listed(true),
            vec![rejected.decision_id.clone()],
            "{backend:?}: within the lifetime"
        );
        assert!(listed(false).is_empty(), "{backend:?}");

        rig.clock.set(deadline_ms + lifetime_ms + 1);
        assert!(listed(true).is_empty(), "{backend:?}: past the lifetime");
        assert_eq!(
            rig.decisions
                .get(&rejected.decision_id)
                .expect("the decision stays readable")
                .state
                .phase,
            DecisionPhase::Rejected
        );

        let open = rig.request(&session_id, "ask-2", None);
        assert_eq!(
            listed(true),
            vec![open.decision_id.clone()],
            "{backend:?}: an open request is listed"
        );
    }
}

/// The identity subject of the member rows: one member of one mob
/// incarnation.
fn member_subject() -> ToolGrantSubject {
    ToolGrantSubject::Identity {
        mob_id: "mob-1".to_string(),
        mob_incarnation: "00000000-0000-4000-8000-000000000001".to_string(),
        identity: "worker-1".to_string(),
    }
}

fn member_shell_grant(subject: &ToolGrantSubject, lifetime: Duration) -> ToolGrantRequest {
    ToolGrantRequest {
        subject: subject.clone(),
        ..shell_grant(&SessionId::new(), lifetime)
    }
}

/// A member's build served by `session_id`: the member seam over the same
/// grants, reading the member's identity first, then its session.
async fn serve_member(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    member: &ToolGrantSubject,
) -> Served {
    serve_subject(machine, session_id, Some(member)).await
}

#[tokio::test]
async fn a_monitor_uses_one_clock_for_a_family_or_two_independent_grants() {
    struct CountReads(AtomicUsize);
    impl ToolGrantClock for CountReads {
        fn now_ms(&self) -> Result<u64, ToolGrantClockError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(T0)
        }
    }

    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let machine = durable.machine(&FakeClock::at(T0));
        let session = SessionId::new();
        let member = member_subject();
        let tools: Arc<[Arc<ToolDef>]> = ["shell", "monitor_start"].into_iter().map(tool).collect();
        let bindings = machine.prepare_bindings(session.clone()).await.unwrap();
        let owner = bindings.tool_visibility_owner().clone();
        let scope = ToolScope::new_with_visibility_owner(
            Arc::clone(&tools),
            HashSet::new(),
            HashSet::new(),
            owner.clone(),
        )
        .unwrap();
        let names = BTreeSet::from([ToolName::from("shell"), ToolName::from("monitor_start")]);
        let install = InstalledToolGrantGate::names(names.clone());
        scope.replace_tool_grant_gate(install.clone()).unwrap();
        let service = machine.tool_grant_service();
        let seam = RuntimeSessionToolGrants::for_member_subject(
            Arc::clone(&service),
            machine.tool_grant_deadlines().clone(),
            session.clone(),
            &member,
        );
        let gate = ToolGrantGate::new(Arc::new(seam), install, owner);
        let clock = Arc::new(CountReads(AtomicUsize::new(0)));
        service.set_clock(clock.clone());
        let check = || gate.admit_dispatch("monitor_start", "monitor-call", None, &tools);

        let bound = service
            .grant(ToolGrantRequest {
                target: ToolGrantTarget::Tool {
                    name: ToolName::from("shell"),
                },
                ..member_shell_grant(&member, REQUESTED_FOR)
            })
            .await
            .unwrap();
        clock.0.store(0, Ordering::SeqCst);
        let missing = check().await.unwrap_err();
        assert_eq!(missing.name, "monitor_start");
        assert_eq!(missing.refusal, ToolGrantRefusal::Required);
        assert_eq!(clock.0.load(Ordering::SeqCst), 1);

        let own = service
            .grant(ToolGrantRequest {
                target: ToolGrantTarget::Tool {
                    name: ToolName::from("monitor_start"),
                },
                ..shell_grant(&session, REQUESTED_FOR)
            })
            .await
            .unwrap();
        clock.0.store(0, Ordering::SeqCst);
        check().await.expect("two live grants across both subjects");
        assert_eq!(clock.0.load(Ordering::SeqCst), 1);

        service
            .revoke(&bound.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        let revoked = check().await.unwrap_err();
        assert_eq!(revoked.name, "shell");
        assert!(matches!(revoked.refusal, ToolGrantRefusal::Revoked { .. }));
        service
            .revoke(&own.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();

        service
            .grant(ToolGrantRequest {
                target: ToolGrantTarget::Family {
                    family: "shell".into(),
                    names,
                },
                ..shell_grant(&session, REQUESTED_FOR)
            })
            .await
            .unwrap();
        clock.0.store(0, Ordering::SeqCst);
        check().await.expect("one family covers both requirements");
        assert_eq!(clock.0.load(Ordering::SeqCst), 1);
    }
}

/// A member's build reads its identity's grants first, then its
/// session's; a plain session's build reads no identity grant; a refusal no
/// grant explains is audited under the member's identity.
#[tokio::test]
async fn a_member_seam_reads_its_identity_then_its_session() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let member_session = SessionId::new();
        let served = serve_member(&machine, &member_session, &member).await;

        let refusal = served
            .call("shell", "call-before-any-grant")
            .await
            .expect_err("no grant covers shell yet");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");
        let store = durable.open();
        let member_audit: Vec<ToolGrantAuditEvent> = store
            .read_tool_grant_audit(member.key().as_str(), None, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, bytes)| ToolGrantAuditRow::decode(&bytes).unwrap().event)
            .collect();
        assert!(
            matches!(
                member_audit.as_slice(),
                [ToolGrantAuditEvent::Refused {
                    reason: ToolGrantRefusalKind::Required,
                    ..
                }]
            ),
            "{backend:?}: the refusal is audited under the identity: {member_audit:?}"
        );
        assert!(
            audit_events(&*store, &member_session).await.is_empty(),
            "{backend:?}: nothing is filed under the member's session"
        );

        machine
            .grant_tool(
                member_shell_grant(&member, Duration::from_mins(1)),
                Some(&member_session),
            )
            .await
            .unwrap();
        served.boundary().await.unwrap();
        assert_eq!(
            served.visible(),
            OPEN,
            "{backend:?}: the identity grant opens shell"
        );
        served.call("shell", "call-under-identity").await.unwrap();

        // A plain session's build reads its own grants only.
        let plain_session = SessionId::new();
        let plain = serve(&machine, &plain_session).await;
        plain.boundary().await.unwrap();
        assert_eq!(
            plain.visible(),
            CLOSED,
            "{backend:?}: an identity grant opens nothing for a plain session"
        );

        // The member's session grant counts too.
        let session_only = SessionId::new();
        let other_member = ToolGrantSubject::Identity {
            mob_id: "mob-1".to_string(),
            mob_incarnation: "00000000-0000-4000-8000-000000000001".to_string(),
            identity: "worker-2".to_string(),
        };
        let other = serve_member(&machine, &session_only, &other_member).await;
        machine
            .grant_tool(shell_grant(&session_only, Duration::from_mins(1)), None)
            .await
            .unwrap();
        other.boundary().await.unwrap();
        assert_eq!(
            other.visible(),
            OPEN,
            "{backend:?}: a member's build reads its session's grants after its identity's"
        );
    }
}

/// An identity grant to a member whose session is
/// served here arms the session's deadline driver for the identity, and the
/// timer expires it with no boundary, dispatch or read.
#[tokio::test]
async fn an_identity_grant_of_a_served_member_expires_by_its_timer() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let session_id = SessionId::new();
        let _served = serve_member(&machine, &session_id, &member).await;
        let grant = machine
            .grant_tool(
                member_shell_grant(&member, Duration::from_millis(200)),
                Some(&session_id),
            )
            .await
            .unwrap();
        assert_eq!(
            machine
                .tool_grant_deadlines()
                .armed_deadline(&session_id, &member.key()),
            Some(grant.expires_at_ms),
            "{backend:?}: the grant arms its identity on the serving session"
        );

        clock.set(grant.expires_at_ms);
        let store = durable.open();
        let mut expired = None;
        for _ in 0..200 {
            let row = stored(&*store, &grant).await;
            if row.status == ToolGrantStatus::Expired {
                expired = Some(row);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let expired = expired.expect("the deadline timer expires the identity grant");
        assert_eq!(expired.ended_at_ms, Some(grant.expires_at_ms));
        let events: Vec<ToolGrantAuditEvent> = store
            .read_tool_grant_audit(member.key().as_str(), None, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, bytes)| ToolGrantAuditRow::decode(&bytes).unwrap().event)
            .collect();
        assert!(
            matches!(
                events.as_slice(),
                [
                    ToolGrantAuditEvent::Granted { .. },
                    ToolGrantAuditEvent::Expired {
                        driver: ToolGrantExpiryDriver::Timer,
                        ..
                    },
                ]
            ),
            "{backend:?}: {events:?}"
        );

        // A disarm of the session forgets its identity's deadline too.
        machine
            .grant_tool(
                member_shell_grant(&member, Duration::from_mins(5)),
                Some(&session_id),
            )
            .await
            .unwrap();
        machine.tool_grant_deadlines().disarm(&session_id);
        assert_eq!(
            machine
                .tool_grant_deadlines()
                .armed_deadline(&session_id, &member.key()),
            None,
            "{backend:?}"
        );
    }
}

/// Ending a subject revokes each of its live
/// grants, records who ended them, and leaves every other subject's grants
/// and its own ended grants as they stand. A read of one grant answers its
/// row (its subject included), and an unknown grant is not found.
#[tokio::test]
async fn ending_a_subject_revokes_its_live_grants_only() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let other = ToolGrantSubject::Identity {
            mob_id: "mob-1".to_string(),
            mob_incarnation: "00000000-0000-4000-8000-000000000001".to_string(),
            identity: "worker-2".to_string(),
        };
        let first = machine
            .grant_tool(member_shell_grant(&member, Duration::from_mins(1)), None)
            .await
            .unwrap();
        let second = machine
            .grant_tool(member_shell_grant(&member, Duration::from_mins(2)), None)
            .await
            .unwrap();
        let revoked_before = machine
            .grant_tool(member_shell_grant(&member, Duration::from_mins(3)), None)
            .await
            .unwrap();
        machine
            .revoke_tool_grant(
                &revoked_before.record.grant_id,
                ToolGrantRevocation::default(),
            )
            .await
            .unwrap();
        let untouched = machine
            .grant_tool(member_shell_grant(&other, Duration::from_mins(1)), None)
            .await
            .unwrap();

        let ended = machine
            .end_tool_grants_of(
                &member,
                ToolGrantRevocation {
                    actor: Some("mob-1".to_string()),
                    reason: Some("identity ended".to_string()),
                },
            )
            .await
            .unwrap();
        assert_eq!(ended, 2, "{backend:?}: the two live grants end");
        let read = machine.tool_grant(&first.record.grant_id).await.unwrap();
        assert_eq!(read.record.subject, member, "{backend:?}");
        assert_eq!(read.status, ToolGrantStatus::Revoked, "{backend:?}");
        assert!(
            matches!(
                machine.tool_grant(&ToolGrantId::mint()).await,
                Err(ToolGrantServiceError::NotFound { .. })
            ),
            "{backend:?}: an unknown grant is not found"
        );
        let store = durable.open();
        for grant in [&first, &second] {
            assert_eq!(
                stored(&*store, grant).await.status,
                ToolGrantStatus::Revoked,
                "{backend:?}"
            );
        }
        assert_eq!(
            stored(&*store, &untouched).await.status,
            ToolGrantStatus::Active,
            "{backend:?}: another identity's grant stays live"
        );
        let events: Vec<ToolGrantAuditEvent> = store
            .read_tool_grant_audit(member.key().as_str(), None, 100)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, bytes)| ToolGrantAuditRow::decode(&bytes).unwrap().event)
            .collect();
        let ends: Vec<_> = events
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    ToolGrantAuditEvent::Revoked { reason: Some(reason), .. }
                        if reason == "identity ended"
                )
            })
            .collect();
        assert_eq!(ends.len(), 2, "{backend:?}: {events:?}");
        assert_eq!(
            machine
                .end_tool_grants_of(&member, ToolGrantRevocation::default())
                .await
                .unwrap(),
            0,
            "{backend:?}: a second end changes nothing"
        );
    }
}

/// A grant that ended with its subject (the identity it was issued to
/// ended) explains no refusal: a later build under the subject's key, a
/// name created again, needs a grant of its own, where an operator's revoke
/// is cited. Both read `revoked`.
#[tokio::test]
async fn a_grant_ended_with_its_subject_explains_no_refusal() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let member_session = SessionId::new();
        let served = serve_member(&machine, &member_session, &member).await;
        let ended = machine
            .grant_tool(
                member_shell_grant(&member, Duration::from_mins(1)),
                Some(&member_session),
            )
            .await
            .unwrap();
        assert_eq!(
            machine
                .end_tool_grants_of(&member, ToolGrantRevocation::default())
                .await
                .unwrap(),
            1,
            "{backend:?}"
        );
        assert_eq!(
            machine
                .tool_grant(&ended.record.grant_id)
                .await
                .unwrap()
                .status,
            ToolGrantStatus::Revoked,
            "{backend:?}: a grant ended with its subject reads revoked"
        );
        let refusal = served
            .call("shell", "call-after-the-subject-ended")
            .await
            .expect_err("an ended grant admits nothing");
        assert_eq!(
            refusal,
            ToolGrantRefusal::Required,
            "{backend:?}: a grant ended with its subject explains nothing"
        );

        let revoked = machine
            .grant_tool(
                member_shell_grant(&member, Duration::from_mins(1)),
                Some(&member_session),
            )
            .await
            .unwrap();
        machine
            .revoke_tool_grant(&revoked.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        let refusal = served
            .call("shell", "call-after-the-revoke")
            .await
            .expect_err("a revoked grant admits nothing");
        assert_eq!(
            refusal,
            ToolGrantRefusal::Revoked {
                grant_id: revoked.record.grant_id.clone(),
            },
            "{backend:?}: an operator's revoke is cited"
        );
    }
}

/// A run-scoped grant to a member identity whose identity ends before the
/// grant's run does ends with the identity: revoked, ended with its subject,
/// its run scope kept. A call of its own run is then refused as needing a
/// grant, citing none, the run's boundary shows nothing, and the run's end
/// changes nothing.
#[tokio::test]
async fn a_run_scoped_identity_grant_ends_with_its_identity() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let member_session = SessionId::new();
        let served = serve_member(&machine, &member_session, &member).await;
        let run = RunId::new();
        let grant = machine
            .grant_tool(
                ToolGrantRequest {
                    run_scope: Some(run.clone()),
                    ..member_shell_grant(&member, Duration::from_mins(10))
                },
                Some(&member_session),
            )
            .await
            .unwrap();
        start_turn(served.turn.as_ref(), &run);
        served.boundary_in(Some(&run)).await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");

        clock.set(T0 + 1_000);
        assert_eq!(
            machine
                .end_tool_grants_of(&member, ToolGrantRevocation::default())
                .await
                .unwrap(),
            1,
            "{backend:?}: the identity's end ends its run-scoped grant"
        );
        let store = durable.open();
        let ended = stored(&*store, &grant).await;
        assert_eq!(ended.status, ToolGrantStatus::Revoked, "{backend:?}");
        assert!(
            ended.subject_ended,
            "{backend:?}: it ended with its subject"
        );
        assert_eq!(ended.ended_at_ms, Some(T0 + 1_000), "{backend:?}");
        assert_eq!(ended.run_scope, Some(run.clone()), "{backend:?}");

        served.boundary_in(Some(&run)).await.unwrap();
        assert_eq!(served.visible(), CLOSED, "{backend:?}");
        served.turn.llm_returned_tool_calls(run.clone(), 1).unwrap();
        let refusal = served
            .call_in("shell", "call-of-its-run-after-the-end", Some(&run))
            .await
            .expect_err("a grant ended with its subject admits nothing");
        assert_eq!(
            refusal,
            ToolGrantRefusal::Required,
            "{backend:?}: no grant is cited"
        );

        served.gate.end_run(&run).await.unwrap();
        assert_eq!(
            stored(&*store, &grant).await,
            ended,
            "{backend:?}: the run's end changes nothing"
        );
    }
}

/// The identity's audit rows as stored, read without settling anything.
async fn identity_audit_events(
    store: &dyn RuntimeStore,
    member: &ToolGrantSubject,
) -> Vec<ToolGrantAuditEvent> {
    store
        .read_tool_grant_audit(member.key().as_str(), None, 100)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, bytes)| ToolGrantAuditRow::decode(&bytes).unwrap().event)
        .collect()
}

/// A run's end and then its identity's end: a run-scoped grant to a member
/// identity whose run ended stays as its run ended it when the identity then
/// ends (the end finds no live grant, changes nothing and records nothing),
/// and a later member of the name, in a run of its own, is refused as
/// needing a grant, its refusal citing no grant of the earlier life.
#[tokio::test]
async fn an_identity_end_after_its_grants_run_ended_changes_nothing() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let member_session = SessionId::new();
        let served = serve_member(&machine, &member_session, &member).await;
        let run = RunId::new();
        let grant = machine
            .grant_tool(
                ToolGrantRequest {
                    run_scope: Some(run.clone()),
                    ..member_shell_grant(&member, Duration::from_mins(10))
                },
                Some(&member_session),
            )
            .await
            .unwrap();
        start_turn(served.turn.as_ref(), &run);
        served.boundary_in(Some(&run)).await.unwrap();
        assert_eq!(served.visible(), OPEN, "{backend:?}");

        // The member's run ends: the grant ends with it.
        clock.set(T0 + 1_000);
        served.gate.end_run(&run).await.unwrap();
        let store = durable.open();
        let run_ended = stored(&*store, &grant).await;
        assert_eq!(run_ended.status, ToolGrantStatus::RunEnded, "{backend:?}");
        assert!(!run_ended.subject_ended, "{backend:?}");
        let audit_before = identity_audit_events(&*store, &member).await;

        // The identity ends: its run-ended grant stays as it stands.
        clock.set(T0 + 2_000);
        assert_eq!(
            machine
                .end_tool_grants_of(
                    &member,
                    ToolGrantRevocation {
                        actor: Some("mob-1".to_string()),
                        reason: Some("identity ended".to_string()),
                    },
                )
                .await
                .unwrap(),
            0,
            "{backend:?}: the identity's end ends no grant"
        );
        assert_eq!(
            stored(&*store, &grant).await,
            run_ended,
            "{backend:?}: the run-ended grant stays as its run ended it"
        );
        assert_eq!(
            identity_audit_events(&*store, &member).await,
            audit_before,
            "{backend:?}: the end records nothing"
        );

        // A later member of the name, on a fresh session, in a run of its own.
        let later_session = SessionId::new();
        let later = serve_member(&machine, &later_session, &member).await;
        let later_run = RunId::new();
        start_turn(later.turn.as_ref(), &later_run);
        later.boundary_in(Some(&later_run)).await.unwrap();
        assert_eq!(later.visible(), CLOSED, "{backend:?}");
        later
            .turn
            .llm_returned_tool_calls(later_run.clone(), 1)
            .unwrap();
        let refusal = later
            .call_in("shell", "call-of-a-later-member", Some(&later_run))
            .await
            .expect_err("no grant of the earlier life admits the later member");
        assert_eq!(refusal, ToolGrantRefusal::Required, "{backend:?}");
        let events = identity_audit_events(&*store, &member).await;
        assert!(
            matches!(
                events.last(),
                Some(ToolGrantAuditEvent::Refused {
                    reason: ToolGrantRefusalKind::Required,
                    grant_id: None,
                    ..
                })
            ),
            "{backend:?}: the refusal cites no grant of the earlier life: {events:?}"
        );
    }
}

/// An agent's ask joins only an open request of its subject's own life:
/// after the member identity's life ended (its member retired) and a new
/// member took the name, the new member's ask for the target an earlier
/// life's open request names holds a request of its own, recording the new
/// life; a second ask in the new life joins that one.
#[tokio::test]
async fn a_new_lifes_ask_never_joins_an_earlier_lifes_request() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let lives = Arc::new(HostRuns::default());
        let member = member_subject();
        lives.set_life(&member, "0.0");
        let (machine, decisions) = machine_taking_requests_seeing(
            &durable,
            &clock,
            Some(Arc::clone(&lives) as Arc<dyn ToolGrantSubjectObserver>),
        );
        let shell = ToolGrantTarget::Family {
            family: "shell".to_string(),
            names: shell_family(),
        };
        let earlier = RuntimeSessionToolGrants::for_member_subject(
            machine.tool_grant_service(),
            machine.tool_grant_deadlines().clone(),
            SessionId::new(),
            &member,
        );
        let earlier_run = RunId::new();
        let first = earlier
            .request_grant(agent_ask(&shell, &earlier_run, "earlier-1"))
            .await
            .expect("the earlier life's request is held");

        // The identity's life ends, and a new member takes the name.
        lives.set_life(&member, "0.1");
        let later = RuntimeSessionToolGrants::for_member_subject(
            machine.tool_grant_service(),
            machine.tool_grant_deadlines().clone(),
            SessionId::new(),
            &member,
        );
        let later_run = RunId::new();
        let second = later
            .request_grant(agent_ask(&shell, &later_run, "later-1"))
            .await
            .expect("the new life's request is held");
        assert_ne!(
            second.decision_id, first.decision_id,
            "{backend:?}: the new life's ask joined the earlier life's request"
        );
        assert!(!second.joined, "{backend:?}");
        let body = ToolGrantIssueBody::of(&decisions.get(&second.decision_id).expect("held"))
            .expect("the body");
        assert_eq!(
            body.subject_life,
            Some(ToolGrantSubjectLife::new("0.1")),
            "{backend:?}: the request records the new life"
        );

        // In its own life, a second ask joins that life's open request.
        let again = later
            .request_grant(agent_ask(&shell, &later_run, "later-2"))
            .await
            .expect("the second ask is answered");
        assert_eq!(again.decision_id, second.decision_id, "{backend:?}");
        assert!(again.joined, "{backend:?}");
    }
}

/// A build asks which gated MCP servers a live server grant covers: a whole
/// server grant and one narrowed to some of its tools both cover their
/// server, a name grant covers none, and a server grant the build finds past
/// its deadline covers nothing and is settled expired by the build. A
/// boundary opens a server grant's gated names its server provides now,
/// within its tools.
#[tokio::test]
async fn a_build_reads_which_gated_servers_a_live_server_grant_covers() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(
            bindings
                .tool_grants()
                .expect("the runtime carries the session's grants"),
        );
        let server = |server: &str, tools: Option<&[&str]>| ToolGrantTarget::McpServer {
            server: server.to_string(),
            tools: tools.map(|tools| tools.iter().map(|tool| ToolName::from(*tool)).collect()),
        };
        for (target, lifetime) in [
            (server("tickets", None), Duration::from_mins(10)),
            (
                server("calendar", Some(&["today"])),
                Duration::from_mins(10),
            ),
            (server("mail", None), Duration::from_mins(1)),
            (
                ToolGrantTarget::Tool {
                    name: ToolName::from("deploy"),
                },
                Duration::from_mins(10),
            ),
        ] {
            machine
                .grant_tool(
                    ToolGrantRequest {
                        subject: ToolGrantSubject::session(session_id.clone()),
                        target,
                        issuer: ToolGrantIssuer::operator(),
                        reason: None,
                        window: ToolGrantWindow::For(lifetime),
                        run_scope: None,
                    },
                    None,
                )
                .await
                .unwrap();
        }
        // The deadline timer is a true observer of the lapsed grant's expiry
        // too, and whichever observes it first records it. This row is about
        // the build's own observation, so the timer is disarmed before the
        // clock moves.
        machine.tool_grant_deadlines().disarm(&session_id);
        clock.set(T0 + 120_000);

        let asked: BTreeSet<String> = ["tickets", "calendar", "mail", "deploy", "unknown"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            grants
                .granted_servers(&asked)
                .await
                .expect("the grants read"),
            BTreeSet::from(["calendar".to_string(), "tickets".to_string()]),
            "{backend:?}"
        );
        assert!(
            grants
                .granted_servers(&BTreeSet::new())
                .await
                .expect("nothing asked reads nothing")
                .is_empty()
        );
        let events = audit_events(durable.open().as_ref(), &session_id).await;
        assert!(
            events.iter().any(|event| matches!(
                event,
                ToolGrantAuditEvent::Expired {
                    driver: ToolGrantExpiryDriver::Build,
                    ..
                }
            )),
            "{backend:?}: the build settles the lapsed grant: {events:?}"
        );

        let names = |names: &[&str]| -> BTreeSet<ToolName> {
            names.iter().map(|name| ToolName::from(*name)).collect()
        };
        let view = GatedToolView::new(
            names(&["close_ticket", "deploy", "open_ticket", "today", "tomorrow"]),
            BTreeMap::from([
                (
                    "tickets".to_string(),
                    names(&["close_ticket", "open_ticket"]),
                ),
                ("calendar".to_string(), names(&["today", "tomorrow"])),
            ]),
        );
        let open: BTreeSet<ToolName> = grants
            .open_names(&view, None)
            .await
            .expect("the grants read")
            .into_inner()
            .into_iter()
            .collect();
        assert_eq!(
            open,
            names(&["close_ticket", "deploy", "open_ticket", "today"]),
            "{backend:?}"
        );
    }
}

/// Both sources offer the same tools. The session keeps its last open set
/// until the next model request, but dispatch checks the current server even
/// in that interval. The host must give a changed source a fresh server name.
#[tokio::test]
async fn a_fresh_mcp_server_inherits_neither_member_nor_session_server_grants() {
    const OLD: &str = "tickets-1";
    const NEW: &str = "tickets-2";
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let member = member_subject();
        let session = SessionId::new();
        let bindings = machine.prepare_bindings(session.clone()).await.unwrap();
        let owner = bindings.tool_visibility_owner();
        let install = InstalledToolGrantGate {
            gates_unconfigured_servers: true,
            ..InstalledToolGrantGate::default()
        };
        owner.replace_tool_grant_gate(install.clone()).unwrap();
        let grants = RuntimeSessionToolGrants::for_member_subject(
            machine.tool_grant_service(),
            machine.tool_grant_deadlines().clone(),
            session.clone(),
            &member,
        );
        let gate = ToolGrantGate::new(Arc::new(grants), install, owner.clone());
        let request = |subject, server: &str, tools| ToolGrantRequest {
            subject,
            target: ToolGrantTarget::McpServer {
                server: server.to_owned(),
                tools,
            },
            issuer: ToolGrantIssuer::operator(),
            reason: None,
            window: ToolGrantWindow::For(Duration::from_mins(10)),
            run_scope: None,
        };
        let read = BTreeSet::from([ToolName::from("read_ticket")]);
        let by_session = ToolGrantSubject::session(session.clone());
        let first = machine
            .grant_tool(request(member.clone(), OLD, None), Some(&session))
            .await
            .unwrap();
        let second = machine
            .grant_tool(request(by_session, OLD, Some(read.clone())), None)
            .await
            .unwrap();
        let call = |server, name, call_id| {
            gate.admit_call(ToolGrantCall {
                server: Some(server),
                name,
                call_id,
                run_id: None,
            })
        };
        let names = BTreeSet::from([
            ToolName::from("read_ticket"),
            ToolName::from("close_ticket"),
        ]);
        let boundary = async |server: &str| {
            owner.extend_tool_grant_gate(server, names.clone()).unwrap();
            let view = GatedToolView::new(
                names.clone(),
                BTreeMap::from([(server.to_owned(), names.clone())]),
            );
            let open = gate.open_names(&view, None).await.unwrap();
            owner
                .apply_tool_grant_open_set(open.into_inner().into_iter().collect())
                .unwrap();
            owner.visibility_state().unwrap().tool_grant_open_names
        };
        let servers = BTreeSet::from([OLD.to_owned(), NEW.to_owned()]);
        let source = ToolProvenance::new(ToolSourceKind::Mcp, NEW);
        assert!(gate.is_gated("read_ticket", Some(&source)));
        assert_eq!(boundary(OLD).await, names, "{backend:?}");
        call(OLD, "close_ticket", "old-identity").await.unwrap();

        // Staging the new server grants nothing, even with both old grants live.
        bindings
            .external_tool_surface()
            .stage_gated_add(NEW.to_owned(), T0)
            .unwrap();
        assert_eq!(
            call(NEW, "read_ticket", "fresh").await,
            Err(ToolGrantRefusal::Required)
        );
        assert!(boundary(NEW).await.is_empty());
        assert_eq!(
            gate.grants().granted_servers(&servers).await.unwrap(),
            BTreeSet::from([OLD.to_owned()])
        );

        // Ending only the identity grant leaves the narrower session grant.
        machine
            .revoke_tool_grant(&first.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        call(OLD, "read_ticket", "old-session").await.unwrap();
        assert_eq!(
            call(NEW, "read_ticket", "still-fresh").await,
            Err(ToolGrantRefusal::Required)
        );
        machine
            .revoke_tool_grant(&second.record.grant_id, ToolGrantRevocation::default())
            .await
            .unwrap();
        assert!(
            gate.grants()
                .granted_servers(&servers)
                .await
                .unwrap()
                .is_empty()
        );

        // The separate, narrower grant opens only the replacement read.
        machine
            .grant_tool(request(member, NEW, Some(read.clone())), Some(&session))
            .await
            .unwrap();
        assert_eq!(boundary(NEW).await, read);
        call(NEW, "read_ticket", "new-grant").await.unwrap();
        assert_eq!(
            call(NEW, "close_ticket", "new-other").await,
            Err(ToolGrantRefusal::Required)
        );
        assert!(matches!(
            call(OLD, "read_ticket", "old-after-replacement").await,
            Err(ToolGrantRefusal::Revoked { .. })
        ));
    }
}

/// The view of a build that gates the MCP server `tickets`, whose server
/// provides `open_ticket` and `close_ticket` now.
fn tickets_view() -> GatedToolView {
    let names: BTreeSet<ToolName> = ["close_ticket", "open_ticket"]
        .into_iter()
        .map(ToolName::from)
        .collect();
    GatedToolView::new(
        names.clone(),
        BTreeMap::from([("tickets".to_string(), names)]),
    )
}

/// A grant of the gated MCP server `tickets` to `session_id`, scoped to the
/// run `run_id`.
fn run_scoped_tickets_grant(session_id: &SessionId, run_id: &RunId) -> ToolGrantRequest {
    ToolGrantRequest {
        subject: ToolGrantSubject::session(session_id.clone()),
        target: ToolGrantTarget::McpServer {
            server: "tickets".to_string(),
            tools: None,
        },
        issuer: ToolGrantIssuer::operator(),
        reason: None,
        window: ToolGrantWindow::For(Duration::from_mins(10)),
        run_scope: Some(run_id.clone()),
    }
}

/// A run-scoped grant of a gated MCP server opens its server's gated names at
/// the boundaries of its own run, and admits that run's calls of the
/// server's tools. Outside any run it opens nothing and stays live, and a
/// build, which belongs to no run, finds it covering no server.
#[tokio::test]
async fn a_run_scoped_server_grant_opens_its_server_in_its_run_only() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(
            bindings
                .tool_grants()
                .expect("the runtime carries the session's grants"),
        );
        let run = RunId::new();
        let grant = machine
            .grant_tool(run_scoped_tickets_grant(&session_id, &run), None)
            .await
            .unwrap();
        assert_eq!(grant.run_scope, Some(run.clone()), "{backend:?}");
        let view = tickets_view();

        start_turn(bindings.turn_state().as_ref(), &run);
        let open: BTreeSet<ToolName> = grants
            .open_names(&view, Some(&run))
            .await
            .expect("the grants read")
            .into_inner()
            .into_iter()
            .collect();
        assert_eq!(
            open,
            view.gated().clone(),
            "{backend:?}: its run opens them"
        );
        bindings
            .turn_state()
            .llm_returned_tool_calls(run.clone(), 1)
            .unwrap();
        grants
            .admit_call(ToolGrantCall {
                name: "open_ticket",
                server: Some("tickets"),
                call_id: "call-of-its-run",
                run_id: Some(&run),
            })
            .await
            .expect("a call of its run is admitted");

        assert!(
            grants
                .open_names(&view, None)
                .await
                .expect("the grants read")
                .into_inner()
                .is_empty(),
            "{backend:?}: outside any run it opens nothing"
        );
        assert!(
            grants
                .granted_servers(&BTreeSet::from(["tickets".to_string()]))
                .await
                .expect("the grants read")
                .is_empty(),
            "{backend:?}: a build covers no server with a run-scoped grant"
        );
        let store = durable.open();
        assert_eq!(
            stored(&*store, &grant).await.status,
            ToolGrantStatus::Active,
            "{backend:?}: it stays live for its run"
        );
    }
}

/// A model-request boundary of a later run ends a run-scoped grant of a gated
/// MCP server: it opens nothing of the server there, the grant is recorded
/// as ended with its run by the boundary, and its own run's boundary opens
/// nothing after that.
#[tokio::test]
async fn a_later_runs_boundary_ends_a_run_scoped_server_grant() {
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let session_id = SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("bindings prepare");
        let grants = Arc::clone(
            bindings
                .tool_grants()
                .expect("the runtime carries the session's grants"),
        );
        let earlier = RunId::new();
        let later = RunId::new();
        let grant = machine
            .grant_tool(run_scoped_tickets_grant(&session_id, &earlier), None)
            .await
            .unwrap();
        let view = tickets_view();

        clock.set(T0 + 1_000);
        start_turn(bindings.turn_state().as_ref(), &later);
        assert!(
            grants
                .open_names(&view, Some(&later))
                .await
                .expect("the grants read")
                .into_inner()
                .is_empty(),
            "{backend:?}: a later run's boundary opens nothing of the server"
        );
        let store = durable.open();
        let ended = stored(&*store, &grant).await;
        assert_eq!(ended.status, ToolGrantStatus::RunEnded, "{backend:?}");
        assert_eq!(ended.run_scope, Some(earlier.clone()), "{backend:?}");
        let events = audit_events(&*store, &session_id).await;
        assert!(
            events.iter().any(|event| matches!(
                event,
                ToolGrantAuditEvent::RunEnded {
                    run_id,
                    driver: ToolGrantExpiryDriver::Boundary,
                    ..
                } if *run_id == earlier
            )),
            "{backend:?}: the boundary ended it with its run: {events:?}"
        );
        assert!(
            matches!(
                grants.open_names(&view, Some(&earlier)).await,
                Err(ToolGrantRefusal::Unavailable { .. })
            ),
            "{backend:?}: a stale run cannot establish a model boundary"
        );
    }
}

/// The shell's MCP server predicate answers what the generated machine
/// admits. For every gate over two servers (its gated servers, its ungated
/// servers and its unconfigured-servers mode) and every server asked, a third
/// one the gate does not know included, the predicate
/// (`meerkat_core::tool_grant::server_is_grant_gated`) and each reader of the
/// gate that answers through it
/// (`SessionToolVisibilityState::tool_grant_gates_server` for dispatch and
/// visibility, `InstalledToolGrantGate::gates_server` for `applies`,
/// `GrantGatedTools::gates_mcp_server` for a grant request) gate exactly the
/// servers a real `MeerkatMachine` admits for `ExtendToolGrantGate` and for
/// `SurfaceStageGatedAdd`. A change to the machine's server guards or to the
/// predicate fails here until the two agree again.
#[tokio::test]
async fn the_server_predicate_answers_what_the_machine_admits() {
    use meerkat_core::tool_grant::{GrantGatedTools, server_is_grant_gated};

    let subsets = || -> [BTreeSet<String>; 4] {
        [
            BTreeSet::new(),
            BTreeSet::from(["a".to_string()]),
            BTreeSet::from(["b".to_string()]),
            BTreeSet::from(["a".to_string(), "b".to_string()]),
        ]
    };
    let mut checked = 0usize;
    let mut gated_count = 0usize;
    for gated in subsets() {
        for ungated in subsets() {
            if !gated.is_disjoint(&ungated) {
                continue;
            }
            for mode in [false, true] {
                for server in ["a", "b", "c"] {
                    let machine = MeerkatMachine::ephemeral();
                    let bindings = machine
                        .prepare_bindings(SessionId::new())
                        .await
                        .expect("bindings prepare");
                    let install = InstalledToolGrantGate {
                        gated_servers: gated.clone(),
                        gates_unconfigured_servers: mode,
                        ungated_servers: ungated.clone(),
                        ..InstalledToolGrantGate::default()
                    };
                    let owner = bindings.tool_visibility_owner();
                    owner
                        .replace_tool_grant_gate(install.clone())
                        .expect("the build installs its gate");
                    let visibility = owner
                        .visibility_state()
                        .expect("the gate reads")
                        .tool_grant_gates_server(server);
                    let installed = install.gates_server(server);
                    let requested = GrantGatedTools {
                        mcp_servers: gated.clone(),
                        unconfigured_mcp_servers: mode,
                        ..GrantGatedTools::default()
                    }
                    .gates_mcp_server(server, &ungated);
                    let extended = owner
                        .extend_tool_grant_gate(
                            server,
                            BTreeSet::from([ToolName::from(format!("{server}_tool"))]),
                        )
                        .is_ok();
                    let staged = bindings
                        .external_tool_surface()
                        .stage_gated_add(server.to_string(), 0)
                        .is_ok();
                    let predicate = server_is_grant_gated(&gated, mode, &ungated, server);
                    let context = format!(
                        "gated {gated:?}, ungated {ungated:?}, mode {mode}, server {server}: \
                         machine extend {extended}, machine stage {staged}, predicate \
                         {predicate}, visibility {visibility}, installed {installed}, \
                         requested {requested}"
                    );
                    assert_eq!(extended, staged, "{context}");
                    assert_eq!(predicate, extended, "{context}");
                    assert_eq!(visibility, extended, "{context}");
                    assert_eq!(installed, extended, "{context}");
                    assert_eq!(requested, extended, "{context}");
                    checked += 1;
                    gated_count += usize::from(extended);
                }
            }
        }
    }
    assert_eq!(
        checked, 54,
        "every gate over two servers, every server asked"
    );
    assert!(
        gated_count > 0 && gated_count < checked,
        "the machine gates some servers and not others: {gated_count} of {checked}"
    );
}

/// A second runtime over the same store cannot insert either subject's
/// grant between the retirement decision and the removal intent. Exercise
/// the real backend writer with an independent handle.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retirement_excludes_new_server_grants_on_both_subjects() {
    use meerkat_core::mcp_attachment::McpAttachmentRefusal;
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let clock = FakeClock::at(T0);
        let machine = durable.machine(&clock);
        let writer = durable.machine(&clock);
        let session = SessionId::new();
        let member = member_subject();
        let grants = RuntimeSessionToolGrants::for_member_subject(
            machine.tool_grant_service(),
            machine.tool_grant_deadlines().clone(),
            session.clone(),
            &member,
        );
        let exposed = BTreeSet::from([ToolName::from("lookup")]);
        // Provision SQLite's grant domain with an unrelated grant.
        writer
            .grant_tool(shell_grant(&session, Duration::from_mins(5)), None)
            .await
            .unwrap();
        for subject in [member, ToolGrantSubject::session(session.clone())] {
            let guard = grants
                .hold_ungranted_mcp_server("search", &exposed)
                .await
                .unwrap();
            let request = ToolGrantRequest {
                subject,
                target: ToolGrantTarget::McpServer {
                    server: "search".into(),
                    tools: Some(BTreeSet::from([ToolName::from("lookup")])),
                },
                issuer: ToolGrantIssuer::operator(),
                reason: None,
                window: ToolGrantWindow::For(Duration::from_mins(5)),
                run_scope: Some(RunId::new()),
            };
            let mut issue = std::pin::pin!(writer.grant_tool(request, None));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), &mut issue)
                    .await
                    .is_err(),
                "a writer crossed the {backend:?} retirement fence"
            );
            drop(guard);
            let grant = issue.await.unwrap();
            assert!(
                matches!(
                    grants.hold_ungranted_mcp_server("search", &exposed).await,
                    Err(McpAttachmentRefusal::Denied)
                ),
                "a run-scoped grant still owns the route"
            );
            writer
                .revoke_tool_grant(&grant.record.grant_id, ToolGrantRevocation::default())
                .await
                .unwrap();
        }
        drop(
            grants
                .hold_ungranted_mcp_server("search", &exposed)
                .await
                .unwrap(),
        );
        // An undecodable grant may name this server. No absence claim.
        durable
            .open()
            .put_tool_grant_if_absent(
                "bad",
                ToolGrantSubject::session(session).key().as_str(),
                b"bad",
                &[],
            )
            .await
            .unwrap();
        assert!(matches!(
            grants.hold_ungranted_mcp_server("search", &exposed).await,
            Err(McpAttachmentRefusal::Unavailable)
        ));
    }
}

/// A name or family grant follows an exposed name even across MCP servers.
/// Neither a raw operation rename nor a new server key retires such a grant.
#[tokio::test]
async fn retirement_respects_the_same_name_grants_as_projection_and_dispatch() {
    use meerkat_core::mcp_attachment::McpAttachmentRefusal;
    for backend in BACKENDS {
        let durable = Durable::new(backend);
        let machine = durable.machine(&FakeClock::at(T0));
        let session = SessionId::new();
        let member = member_subject();
        let grants = RuntimeSessionToolGrants::for_member_subject(
            machine.tool_grant_service(),
            machine.tool_grant_deadlines().clone(),
            session.clone(),
            &member,
        );
        let exposed = BTreeSet::from([ToolName::from("lookup")]);
        let targets = [
            (
                member,
                ToolGrantTarget::Tool {
                    name: "lookup".into(),
                },
            ),
            (
                ToolGrantSubject::session(session.clone()),
                ToolGrantTarget::Family {
                    family: "directory".into(),
                    names: exposed.clone(),
                },
            ),
        ];
        for (subject, target) in targets {
            let issued = machine
                .grant_tool(
                    ToolGrantRequest {
                        subject,
                        target,
                        issuer: ToolGrantIssuer::operator(),
                        reason: None,
                        window: ToolGrantWindow::For(Duration::from_mins(5)),
                        run_scope: None,
                    },
                    Some(&session),
                )
                .await
                .unwrap();
            for server in ["search", "replacement"] {
                let view = GatedToolView::new(
                    exposed.clone(),
                    BTreeMap::from([(server.to_owned(), exposed.clone())]),
                );
                assert!(
                    grants
                        .open_names(&view, None)
                        .await
                        .unwrap()
                        .contains("lookup")
                );
                grants
                    .admit_call(ToolGrantCall {
                        name: "lookup",
                        server: Some(server),
                        call_id: server,
                        run_id: None,
                    })
                    .await
                    .unwrap();
                assert!(matches!(
                    grants.hold_ungranted_mcp_server(server, &exposed).await,
                    Err(McpAttachmentRefusal::Denied)
                ));
                drop(
                    grants
                        .hold_ungranted_mcp_server(
                            server,
                            &BTreeSet::from([ToolName::from("unrelated")]),
                        )
                        .await
                        .unwrap(),
                );
            }
            machine
                .revoke_tool_grant(&issued.record.grant_id, ToolGrantRevocation::default())
                .await
                .unwrap();
        }
        drop(
            grants
                .hold_ungranted_mcp_server("search", &exposed)
                .await
                .unwrap(),
        );
    }
}
