//! Register history, citation and participant input over JSON-RPC.
//!
//! The readback is asked through the handler on an RPC runtime: on one
//! whose host bound nothing, and on one whose host bound a register service
//! to one mob member in its seat, which is how a mob binds the register
//! service of each member it builds. The host of these rows is the rows'
//! own: it seats the members, answers one decision grant and holds what it
//! answered. No stock host declares a grant.

#![allow(clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use meerkat::{
    WorkDecisionGrant, WorkDecisionGrantAnswer, WorkDecisionScope, WorkDecisionTopic, WorkGrantRef,
    WorkGrantSource, WorkItemId, WorkMemberSeat, WorkOrderDesignation, WorkOrderHoldAnswer,
    WorkOrderParty, WorkOwnerKey, WorkParticipantRole, WorkRegisterError, WorkRegisterHostAnswer,
    WorkRegisterHostFacts, WorkRegisterInput, WorkRegisterOutcome, WorkRegisterReadback,
    WorkRegisterReceipt, WorkRegisterRefusal, WorkRegisterRequest, WorkRegisterRole,
    WorkRegisterSeatAnswer, WorkRegisterService, WorkRegisterStore, WorkResponsibilityId,
    WorkRulingException, WorkRulingId, WorkRulingState, WorkVerdict,
};
use serde_json::{Value, json};

use super::{handle_register_read, map_work_register_error, register_read_response};
use crate::error;
use crate::protocol::{RpcId, RpcRequest, RpcResponse};
use crate::router::{MethodRouter, NotificationSink, ProcessDefaultRoute};
use crate::session_runtime::SessionRuntime;

const INCARNATION: &str = "0190a7c8-1111-4222-8333-444455556666";

fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("alpha", name).expect("a member's owner key")
}

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(INCARNATION.parse().expect("an incarnation"), generation)
}

fn party(name: &str, generation: u64) -> WorkOrderParty {
    WorkOrderParty::mob_member(member(name), seat(generation)).expect("a member's party")
}

fn to(name: &str) -> WorkOrderDesignation {
    WorkOrderDesignation::local(member(name))
}

fn scope() -> WorkDecisionScope {
    WorkDecisionScope::new([WorkDecisionTopic::new("release.cut").expect("topic")]).expect("scope")
}

/// The grant the rows' host answers for the chair, with its source.
fn chair_grant() -> WorkDecisionGrant {
    WorkDecisionGrant::new(
        WorkGrantRef::new("grant-release-chair").expect("grant name"),
        WorkGrantSource::host_declaration("mob-definition/alpha").expect("grant source"),
    )
}

/// The host of these rows: the seats it places now, and the one decision
/// grant it declared (a party in its seat, for one piece of work). It holds
/// every answer it gave. While `unreadable` it cannot read its own roster.
struct RowHost {
    seats: Mutex<BTreeMap<WorkOwnerKey, WorkMemberSeat>>,
    granted: Mutex<Option<(WorkOrderParty, WorkItemId)>>,
    unreadable: AtomicBool,
}

impl RowHost {
    /// The host seats the member `name` in `generation` from now on.
    fn seat(&self, name: &str, generation: u64) {
        self.seats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(member(name), seat(generation));
    }

    /// The host seats no member `name` from now on.
    fn unseat(&self, name: &str) {
        self.seats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&member(name));
    }
}

#[async_trait::async_trait]
impl WorkRegisterHostFacts for RowHost {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkRegisterSeatAnswer {
        if self.unreadable.load(Ordering::Relaxed) {
            return WorkRegisterSeatAnswer::NotKnown;
        }
        self.seats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .map_or(WorkRegisterSeatAnswer::NotSeated, |seat| {
                WorkRegisterSeatAnswer::Seated(*seat)
            })
    }

    async fn decision_grant(
        &self,
        party: &WorkOrderParty,
        work: &WorkItemId,
        _scope: &WorkDecisionScope,
    ) -> WorkDecisionGrantAnswer {
        let granted = self.granted.lock().unwrap_or_else(PoisonError::into_inner);
        match granted.as_ref() {
            Some((holder, about)) if holder == party && about == work => {
                WorkDecisionGrantAnswer::Granted(chair_grant())
            }
            _ => WorkDecisionGrantAnswer::NotGranted,
        }
    }

    // This host's record of seatings is its seat table, and it seated
    // nobody after anybody: its own reading, said by name.
    async fn succession(
        &self,
        _work: &WorkItemId,
        _earlier: &WorkOrderParty,
        _later: &WorkOrderParty,
    ) -> meerkat::WorkSuccessionAnswer {
        meerkat::WorkSuccessionAnswer::DoesNotSucceed
    }

    // It records no succession, so it serves no use of one: its own
    // statement, said by name.
    async fn use_succession(
        &self,
        _work: &WorkItemId,
        _earlier: &WorkOrderParty,
        _later: &WorkOrderParty,
        _generation: u64,
    ) -> meerkat::WorkSuccessionUseAnswer {
        meerkat::WorkSuccessionUseAnswer::NotServed
    }

    fn commit_while_current(
        &self,
        _answers: &[WorkRegisterHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> WorkOrderHoldAnswer {
        commit();
        WorkOrderHoldAnswer::Held
    }
}

/// A register on the Memory stores with the rows' host: `liaison` sits in
/// generation 3, `chair` in 5, `reviewer` in 1, `outsider` in 2.
struct Rig {
    graph: Arc<meerkat::MemoryWorkGraphStore>,
    register: Arc<dyn WorkRegisterStore>,
    host: Arc<RowHost>,
    made: AtomicU64,
}

/// What stands after the rows' scenario.
struct Standing {
    id: WorkResponsibilityId,
    work: WorkItemId,
    replaced: WorkRulingId,
    operative: WorkRulingId,
}

fn committed(
    step: &str,
    result: Result<WorkRegisterOutcome, WorkRegisterError>,
) -> WorkRegisterReceipt {
    match result {
        Ok(WorkRegisterOutcome::Committed { receipt, .. }) => receipt,
        other => panic!("{step}: expected a committed input, got {other:?}"),
    }
}

impl Rig {
    fn new() -> Self {
        let graph = Arc::new(meerkat::MemoryWorkGraphStore::new());
        let register: Arc<dyn WorkRegisterStore> =
            Arc::new(meerkat::MemoryWorkRegisterStore::beside(graph.clone()));
        let seats = [
            ("liaison", 3),
            ("chair", 5),
            ("reviewer", 1),
            ("outsider", 2),
        ]
        .into_iter()
        .map(|(name, generation)| (member(name), seat(generation)))
        .collect();
        Self {
            graph,
            register,
            host: Arc::new(RowHost {
                seats: Mutex::new(seats),
                granted: Mutex::new(None),
                unreadable: AtomicBool::new(false),
            }),
            made: AtomicU64::new(0),
        }
    }

    fn graph(&self) -> meerkat::WorkGraphService {
        meerkat::WorkGraphService::with_scope(
            self.graph.clone(),
            "realm-a",
            meerkat::WorkNamespace::default(),
        )
    }

    /// The register service a host binds to the member `name` in the seat
    /// `generation`, with the host's answers.
    fn as_member(&self, name: &str, generation: u64) -> WorkRegisterService {
        let host: Arc<dyn WorkRegisterHostFacts> = self.host.clone();
        WorkRegisterService::new(self.graph(), self.register.clone())
            .with_host_facts(host)
            .bound_to(
                meerkat::WorkActor::mob_member(member(name), seat(generation))
                    .expect("a member's actor"),
            )
    }

    fn request(&self, input: WorkRegisterInput) -> WorkRegisterRequest {
        let made = self.made.fetch_add(1, Ordering::Relaxed);
        WorkRegisterRequest::new(
            meerkat::WorkAdmissionKey::new(format!("register-read-row-{made}")).expect("key"),
            input,
        )
    }

    /// The liaison opens the responsibility for an item it holds, names the
    /// reviewer as consulted and binds the chair as decider on the grant
    /// the host declared; the chair rules twice, the second ruling in place
    /// of the first, each with an exception.
    async fn ruled_twice(&self) -> Standing {
        let graph = self.graph();
        let open = graph
            .create(meerkat::CreateWorkItemRequest {
                title: "release plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("create the item");
        let work = graph
            .claim(meerkat::ClaimWorkItemRequest {
                id: open.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: open.revision,
                owner: meerkat::WorkOwner::new(member("liaison")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("claim the item")
            .id;
        *self
            .host
            .granted
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((party("chair", 5), work.clone()));

        let liaison = self.as_member("liaison", 3);
        let chair = self.as_member("chair", 5);
        let opened = committed(
            "open",
            liaison
                .input(self.request(WorkRegisterInput::open(work.clone())))
                .await,
        );
        let id = opened.responsibility_id.clone();
        let named = committed(
            "name",
            liaison
                .input(self.request(WorkRegisterInput::name(
                    id.clone(),
                    opened.responsibility_version,
                    to("reviewer"),
                    WorkParticipantRole::Consulted,
                )))
                .await,
        );
        let bound = committed(
            "bind the decider",
            liaison
                .input(self.request(WorkRegisterInput::bind_decider(
                    id.clone(),
                    named.responsibility_version,
                    to("chair"),
                    scope(),
                )))
                .await,
        );
        let proposed = committed(
            "propose",
            liaison
                .input(self.request(WorkRegisterInput::propose(
                    id.clone(),
                    bound.responsibility_version,
                    scope(),
                    "Cut on Friday?",
                )))
                .await,
        );
        let first = committed(
            "the first ruling",
            chair
                .input(
                    self.request(
                        WorkRegisterInput::rule(
                            id.clone(),
                            proposed.responsibility_version,
                            proposed.proposal_id.clone().expect("the proposal"),
                            WorkVerdict::Approved,
                            "Cut on Friday.",
                        )
                        .with_exception(WorkRulingException::general(
                            "Not while the audit is open.",
                        )),
                    ),
                )
                .await,
        );
        let replaced = first.ruling_id.clone().expect("the first ruling");
        let proposed_again = committed(
            "propose again",
            liaison
                .input(self.request(WorkRegisterInput::propose(
                    id.clone(),
                    first.responsibility_version,
                    scope(),
                    "Cut on Monday instead?",
                )))
                .await,
        );
        let second = committed(
            "the second ruling",
            chair
                .input(
                    self.request(
                        WorkRegisterInput::rule(
                            id.clone(),
                            proposed_again.responsibility_version,
                            proposed_again.proposal_id.clone().expect("the proposal"),
                            WorkVerdict::Approved,
                            "Cut on Monday.",
                        )
                        .with_exception(WorkRulingException::general(
                            "The notes may follow on Tuesday.",
                        ))
                        .superseding(replaced.clone()),
                    ),
                )
                .await,
        );
        Standing {
            id,
            work,
            replaced,
            operative: second.ruling_id.expect("the second ruling"),
        }
    }
}

/// An RPC runtime of realm `realm-a` whose host bound no register.
fn runtime(temp: &tempfile::TempDir) -> Arc<SessionRuntime> {
    let store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
    let runtime = SessionRuntime::new(
        meerkat::AgentFactory::new(temp.path().join("sessions")),
        meerkat_core::Config::default(),
        10,
        meerkat::PersistenceBundle::new_with_subsystem_stores(
            store,
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
            Arc::new(meerkat::MemoryScheduleStore::new()),
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
        )
        .expect("persistence"),
        crate::router::NotificationSink::noop(),
    )
    .expect("compose the RPC session runtime");
    runtime.set_realm_context(
        Some(meerkat_core::connection::RealmId::parse("realm-a").expect("realm id")),
        None,
        None,
    );
    Arc::new(runtime)
}

async fn read(runtime: &Arc<SessionRuntime>, params: Option<Value>) -> RpcResponse {
    let params = params.map(|params| serde_json::value::to_raw_value(&params).expect("raw params"));
    handle_register_read(Some(RpcId::Num(1)), params.as_deref(), Arc::clone(runtime)).await
}

/// The bytes of a successful response's result.
fn result_text(response: &RpcResponse) -> &str {
    assert!(response.error.is_none(), "{:?}", response.error);
    response.result.as_ref().expect("result").get()
}

/// The code, message and data of a failed response.
fn error_parts(response: &RpcResponse) -> (i32, String, Option<Value>) {
    assert!(response.result.is_none(), "an error carries no result");
    let error = response.error.as_ref().expect("error");
    (error.code, error.message.clone(), error.data.clone())
}

fn refused(code: &str) -> Option<Value> {
    Some(json!({"work_register_refusal": {"code": code}}))
}

/// The read refuses malformed params before the register is asked, on a
/// server whose host bound a register and on one whose host bound none:
/// exactly one of the two names is given, and no field names a party, a
/// scope or a role.
#[tokio::test]
async fn the_register_read_refuses_malformed_params() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let unbound = runtime(&temp);
    let bound = runtime(&temp);
    bound.set_work_register_service(Some(rig.as_member("liaison", 3)));

    for params in [
        None,
        Some(json!({})),
        Some(json!({"responsibility_id": standing.id, "work_id": standing.work})),
        Some(json!({"responsibility_id": ""})),
        Some(json!({"responsibility_id": 7})),
        Some(json!({"work_id": standing.work, "actor": {"kind": "local"}})),
        Some(json!({"work_id": standing.work, "reader_role": "decider"})),
        Some(json!({"responsibility_id": standing.id, "realm_id": "realm-a"})),
        Some(json!({"responsibility_id": standing.id, "namespace": "default"})),
    ] {
        let shown = format!("{params:?}");
        for (server, runtime) in [("unbound", &unbound), ("bound", &bound)] {
            let (code, _, data) = error_parts(&read(runtime, params.clone()).await);
            assert_eq!(
                (code, data),
                (error::INVALID_PARAMS, None),
                "{server}: {shown}"
            );
        }
    }
}

/// A server whose host bound no register service answers the typed refusal
/// `actor_required` and reads nothing, whatever the request names; and a
/// host that unbinds its register leaves the server there again.
#[tokio::test]
async fn a_server_whose_host_bound_no_register_answers_actor_required() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let runtime = runtime(&temp);
    assert!(
        runtime.work_register_service().is_none(),
        "the runtime holds no register service unless its host binds one"
    );
    let actor_required = (
        error::INVALID_PARAMS,
        WorkRegisterRefusal::ActorRequired.to_string(),
        refused("actor_required"),
    );
    let asks = [
        json!({"responsibility_id": standing.id}),
        json!({"work_id": standing.work}),
        json!({"responsibility_id": "resp_no_such"}),
    ];
    for params in &asks {
        assert_eq!(
            error_parts(&read(&runtime, Some(params.clone())).await),
            actor_required,
            "{params}"
        );
    }

    runtime.set_work_register_service(Some(rig.as_member("liaison", 3)));
    assert!(read(&runtime, Some(asks[0].clone())).await.error.is_none());
    runtime.set_work_register_service(None);
    for params in &asks {
        assert_eq!(
            error_parts(&read(&runtime, Some(params.clone())).await),
            actor_required,
            "unbound again: {params}"
        );
    }

    // A register service the host left bound to no party is the same to a
    // caller: the service's own refusal.
    let host: Arc<dyn WorkRegisterHostFacts> = rig.host.clone();
    runtime.set_work_register_service(Some(
        WorkRegisterService::new(rig.graph(), rig.register.clone()).with_host_facts(host),
    ));
    for params in &asks {
        assert_eq!(
            error_parts(&read(&runtime, Some(params.clone())).await),
            actor_required,
            "a service bound to no party: {params}"
        );
    }
}

/// Where a host bound a member's register service, the read answers that
/// member, by the responsibility's id and by its work item, the document
/// the tool `workgraph_register_read` answers it, in the same bytes. The
/// document holds what stands: the replaced ruling as superseded with the
/// ruling that replaced it, the operative ruling with its exception, and
/// the decider's grant with its source as the host answered them.
#[tokio::test]
async fn the_read_of_a_bound_member_is_the_tools_answer_in_the_same_bytes() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let runtime = runtime(&temp);

    for (name, generation, role) in [
        ("liaison", 3, WorkRegisterRole::Responsible),
        ("chair", 5, WorkRegisterRole::Decider),
        ("reviewer", 1, WorkRegisterRole::Consulted),
    ] {
        let service = rig.as_member(name, generation);
        runtime.set_work_register_service(Some(service.clone()));
        let mut documents = Vec::new();
        for params in [
            json!({"responsibility_id": standing.id}),
            json!({"work_id": standing.work}),
        ] {
            let response = read(&runtime, Some(params.clone())).await;
            let answered = result_text(&response).to_string();
            let tool = meerkat::handle_work_register_tools_call(
                &service,
                "workgraph_register_read",
                &params,
            )
            .await
            .expect("the tool reads");
            assert_eq!(
                answered,
                serde_json::to_string(&tool).expect("the tool's answer writes"),
                "{name}: {params}"
            );
            documents.push(answered);
        }
        assert_eq!(documents[0], documents[1], "{name}: one responsibility");

        let readback: WorkRegisterReadback =
            serde_json::from_str(&documents[0]).expect("the result is a readback");
        assert_eq!(readback.reader_role, role, "{name}");
        assert_eq!(readback.responsibility.id, standing.id);
        assert_eq!(readback.responsibility.responsible, party("liaison", 3));

        let [operative] = readback.operative.as_slice() else {
            panic!("{name}: one ruling stands: {:?}", readback.operative);
        };
        assert_eq!(operative.ruling.id, standing.operative);
        assert_eq!(operative.ruling.state, WorkRulingState::Operative);
        assert_eq!(operative.ruling.supersedes, Some(standing.replaced.clone()));
        assert_eq!(operative.ruling.grant, chair_grant());
        assert_eq!(operative.ruling.decider.party, party("chair", 5));
        assert_eq!(
            readback
                .operative_exceptions()
                .map(|(ruling, exception)| (ruling.clone(), exception.text.clone()))
                .collect::<Vec<_>>(),
            vec![(
                standing.operative.clone(),
                "The notes may follow on Tuesday.".to_string()
            )]
        );

        let [superseded] = readback.superseded.as_slice() else {
            panic!("{name}: one ruling was replaced: {:?}", readback.superseded);
        };
        assert_eq!(superseded.ruling.id, standing.replaced);
        assert_eq!(superseded.ruling.state, WorkRulingState::Superseded);
        assert_eq!(
            superseded.ruling.superseded_by,
            Some(standing.operative.clone())
        );
        assert_eq!(superseded.ruling.statement, "Cut on Friday.");
        assert_eq!(superseded.ruling.grant, chair_grant());
    }
}

/// A member that takes no part reads nothing, and learns nothing: its read
/// answers exactly as a read of a responsibility that does not exist. A
/// later seat under the responsible member's name is such a member: the
/// name alone makes no successor.
#[tokio::test]
async fn a_member_with_no_part_and_a_later_seat_of_the_same_name_read_nothing() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let runtime = runtime(&temp);
    let not_found = (
        error::INVALID_PARAMS,
        WorkRegisterRefusal::ResponsibilityNotFound.to_string(),
        refused("responsibility_not_found"),
    );

    for (name, generation) in [("outsider", 2), ("liaison", 4), ("chair", 6)] {
        // The seat the host seats that member in now: the outsider's own,
        // and for the two names of the responsibility a later seat the
        // host moved the member to.
        rig.host.seat(name, generation);
        runtime.set_work_register_service(Some(rig.as_member(name, generation)));
        for params in [
            json!({"responsibility_id": standing.id}),
            json!({"work_id": standing.work}),
            json!({"responsibility_id": "resp_no_such"}),
            json!({"work_id": "work_no_such"}),
            json!({"work_id": ""}),
        ] {
            assert_eq!(
                error_parts(&read(&runtime, Some(params.clone())).await),
                not_found,
                "{name} in generation {generation}: {params}"
            );
        }
    }

    // The handler's own body answers the same without a runtime.
    let outsider = rig.as_member("outsider", 2);
    let asked = meerkat_contracts::WorkRegisterReadParams::by_responsibility(standing.id.clone());
    assert_eq!(
        error_parts(&register_read_response(Some(RpcId::Num(2)), Some(&outsider), asked).await),
        not_found
    );
}

/// The binding is the server's, a fact its host states, and not a
/// connection's: two connections of one server whose host bound a member's
/// register both read as that member, the same document in the same bytes,
/// and a request of either that names a party is refused at parse.
#[tokio::test]
async fn two_connections_of_a_bound_server_both_read_as_the_bound_party() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let runtime = runtime(&temp);
    let chair = rig.as_member("chair", 5);
    runtime.set_work_register_service(Some(chair.clone()));

    let config_store: Arc<dyn meerkat_core::ConfigStore> =
        Arc::new(meerkat_core::MemoryConfigStore::new(
            meerkat_core::Config::default(),
            meerkat_models::canonical(),
        ));
    let connection = || {
        MethodRouter::new_on_connection(
            Arc::clone(&runtime),
            Arc::clone(&config_store),
            NotificationSink::noop(),
            ProcessDefaultRoute::Leave,
        )
        .expect("a connection of the server")
    };
    let connections = [("first", connection()), ("second", connection())];

    let params = json!({"work_id": standing.work});
    let tool = meerkat::handle_work_register_tools_call(&chair, "workgraph_register_read", &params)
        .await
        .expect("the tool reads");
    let as_the_chair = serde_json::to_string(&tool).expect("the tool's answer writes");
    let ask = |params: &Value| RpcRequest {
        jsonrpc: "2.0".to_string(),
        method: "workgraph/register/read".to_string(),
        params: Some(serde_json::value::to_raw_value(params).expect("raw params")),
        id: Some(RpcId::Num(7)),
    };
    for (name, router) in &connections {
        let response = router
            .dispatch(ask(&params))
            .await
            .expect("the read is answered");
        assert_eq!(result_text(&response), as_the_chair, "{name} connection");
        let readback: WorkRegisterReadback =
            serde_json::from_str(result_text(&response)).expect("the result is a readback");
        assert_eq!(readback.reader_role, WorkRegisterRole::Decider, "{name}");

        // No request selects or changes the party.
        for naming in [
            json!({"work_id": standing.work, "actor": party("liaison", 3)}),
            json!({"work_id": standing.work, "party": party("liaison", 3)}),
            json!({"work_id": standing.work, "as": "liaison"}),
            json!({"work_id": standing.work, "session_id": "0190a7c8-0000-7000-8000-000000000001"}),
        ] {
            let response = router
                .dispatch(ask(&naming))
                .await
                .expect("the read is answered");
            let (code, _, data) = error_parts(&response);
            assert_eq!(
                (code, data),
                (error::INVALID_PARAMS, None),
                "{name} connection: {naming}"
            );
        }
    }
}

/// The binding does not outlive the seat. The read judges the bound
/// member's seat against the seat the host answers now, at each call and
/// before any record is read: a server bound for a seat the member has left
/// answers exactly what a party with no part reads (the same code, message
/// and data, so "moved" cannot be told from "never"), also where the host
/// seats the member nowhere; once the host seats the member in that seat
/// again the server reads again. A host that cannot read its roster answers
/// `authority_not_known` whatever the request names, which tells nothing
/// about any responsibility.
#[tokio::test]
async fn a_server_bound_for_a_seat_the_member_left_reads_as_no_part() {
    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let bound = runtime(&temp);
    bound.set_work_register_service(Some(rig.as_member("chair", 5)));
    let stranger = runtime(&temp);
    stranger.set_work_register_service(Some(rig.as_member("outsider", 2)));

    let asks = [
        json!({"responsibility_id": standing.id}),
        json!({"work_id": standing.work}),
    ];
    let no_such = json!({"responsibility_id": "resp_no_such"});
    for params in &asks {
        assert!(
            read(&bound, Some(params.clone())).await.error.is_none(),
            "the chair in its seat reads: {params}"
        );
    }
    // What a party with no part reads, in its own current seat.
    let no_part = error_parts(&read(&stranger, Some(asks[0].clone())).await);
    assert_eq!(
        no_part,
        (
            error::INVALID_PARAMS,
            WorkRegisterRefusal::ResponsibilityNotFound.to_string(),
            refused("responsibility_not_found"),
        )
    );

    // The host moves the member to another seat: the server was bound for
    // the seat it left.
    rig.host.seat("chair", 6);
    for params in asks.iter().chain([&no_such]) {
        assert_eq!(
            error_parts(&read(&bound, Some(params.clone())).await),
            no_part,
            "bound for a seat the member left: {params}"
        );
    }
    // The host seats the member nowhere.
    rig.host.unseat("chair");
    for params in &asks {
        assert_eq!(
            error_parts(&read(&bound, Some(params.clone())).await),
            no_part,
            "bound for a member the host seats nowhere: {params}"
        );
    }
    // The host seats the member in that very seat again.
    rig.host.seat("chair", 5);
    for params in &asks {
        assert!(
            read(&bound, Some(params.clone())).await.error.is_none(),
            "the chair in its seat again reads: {params}"
        );
    }

    // The host cannot read its roster: nothing is read, for the party with
    // a part and for the party with none alike, whatever the request names.
    rig.host.unreadable.store(true, Ordering::Relaxed);
    let not_known = (
        error::INVALID_PARAMS,
        WorkRegisterRefusal::AuthorityNotKnown.to_string(),
        refused("authority_not_known"),
    );
    for (server, runtime) in [("the chair's", &bound), ("the outsider's", &stranger)] {
        for params in asks.iter().chain([&no_such]) {
            assert_eq!(
                error_parts(&read(runtime, Some(params.clone())).await),
                not_known,
                "{server} server while the roster is unreadable: {params}"
            );
        }
    }
    rig.host.unreadable.store(false, Ordering::Relaxed);
    assert!(read(&bound, Some(asks[0].clone())).await.error.is_none());
}

/// A register call that fails without a refusal keeps the mapping of the
/// other `workgraph/*` methods, and a refusal is typed data beside its own
/// sentence.
#[test]
fn a_register_error_that_is_no_refusal_keeps_the_workgraph_mapping() {
    let parts = |error: WorkRegisterError| {
        let (code, _, data) = error_parts(&map_work_register_error(Some(RpcId::Num(1)), error));
        (code, data)
    };
    assert_eq!(
        parts(WorkRegisterError::from(
            meerkat::WorkGraphError::UnsupportedBackend("memory".to_string())
        )),
        (
            meerkat_contracts::ErrorCode::CapabilityUnavailable.jsonrpc_code(),
            None
        )
    );
    assert_eq!(
        parts(WorkRegisterError::from(
            meerkat::WorkGraphError::InvalidInput("work id".to_string())
        )),
        (error::INVALID_PARAMS, None)
    );
    for refusal in [
        WorkRegisterRefusal::AuthorityNotKnown,
        WorkRegisterRefusal::NotTheSuccessor,
    ] {
        let code = refusal.code();
        let sentence = refusal.to_string();
        assert_eq!(
            error_parts(&map_work_register_error(
                Some(RpcId::Num(2)),
                WorkRegisterError::from(refusal)
            )),
            (error::INVALID_PARAMS, sentence, refused(code))
        );
    }
}

/// A single host principal, authorized independently by the session owner
/// and by its place in the register. The host supplies a fresh immutable
/// session image on each request. No caller supplies a session or text.
#[cfg(feature = "workgraph")]
#[tokio::test]
async fn cite_rechecks_host_source_and_pinned_approval_through_the_router() {
    use meerkat::{WorkInstructionReader, WorkInstructionSource, WorkNamespace, WorkProposalId};
    use meerkat_core::{
        InstructionKey, InstructionLowering, InstructionNamespace, InstructionRevision,
        InstructionRunStart, InstructionSlot, Session, SessionInstructionChange,
        SessionInstructionWrite,
    };

    const WORDS: &str = "  Keep café labels.\nDo not send.  ";
    struct Owner {
        session: Session,
        principal: WorkOwnerKey,
        responsibility: WorkResponsibilityId,
        slot: InstructionSlot,
        readable: AtomicBool,
    }
    impl WorkInstructionSource for Owner {
        fn for_proposal(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            responsibility: &WorkResponsibilityId,
            topics: &WorkDecisionScope,
            slot: &InstructionSlot,
        ) -> Option<&Session> {
            (principal == &self.principal
                && realm == "realm-a"
                && ns == &WorkNamespace::default()
                && responsibility == &self.responsibility
                && topics == &scope()
                && slot == &self.slot)
                .then_some(&self.session)
        }

        fn for_citation(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            responsibility: &WorkResponsibilityId,
            _proposal: &WorkProposalId,
            slot: &InstructionSlot,
        ) -> Option<&Session> {
            self.readable.load(Ordering::Relaxed).then_some(())?;
            self.for_proposal(principal, realm, ns, responsibility, &scope(), slot)
        }
    }
    struct Reader(Arc<Owner>, WorkProposalId);
    #[async_trait::async_trait]
    impl WorkInstructionReader for Reader {
        async fn open(
            &self,
            principal: &WorkOwnerKey,
            realm: &str,
            ns: &WorkNamespace,
            responsibility: &WorkResponsibilityId,
            proposal: &WorkProposalId,
            slot: &InstructionSlot,
        ) -> Option<Arc<dyn WorkInstructionSource + Send>> {
            if proposal != &self.1 {
                return None;
            }
            self.0
                .for_citation(principal, realm, ns, responsibility, proposal, slot)?;
            Some(self.0.clone())
        }
    }

    let temp = tempfile::TempDir::new().expect("temp dir");
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let runtime = runtime(&temp);
    let config_store: Arc<dyn meerkat_core::ConfigStore> =
        Arc::new(meerkat_core::MemoryConfigStore::new(
            meerkat_core::Config::default(),
            meerkat_models::canonical(),
        ));
    let router = MethodRouter::new_on_connection(
        Arc::clone(&runtime),
        config_store,
        NotificationSink::noop(),
        ProcessDefaultRoute::Leave,
    )
    .expect("a connection");
    let ask = |params: &Value| RpcRequest {
        jsonrpc: "2.0".to_string(),
        method: "workgraph/register/cite".to_string(),
        params: Some(serde_json::value::to_raw_value(params).expect("raw params")),
        id: Some(RpcId::Num(7)),
    };
    let liaison = rig.as_member("liaison", 3);
    let version = liaison
        .readback(&standing.id)
        .await
        .expect("read")
        .responsibility
        .version;
    let principal = WorkOwnerKey::principal("release-office").expect("principal");
    let named = committed(
        "consulted",
        liaison
            .input(rig.request(WorkRegisterInput::name(
                standing.id.clone(),
                version,
                WorkOrderDesignation::local(principal.clone()),
                WorkParticipantRole::Consulted,
            )))
            .await,
    );
    let service = WorkRegisterService::new(rig.graph(), rig.register.clone())
        .with_host_facts(rig.host.clone())
        .bound_to(meerkat::WorkActor::host_principal(principal.clone()).expect("host binding"));
    let slot = InstructionSlot {
        namespace: InstructionNamespace::new("release").expect("namespace"),
        key: InstructionKey::new("notes").expect("key"),
    };
    let mut session = Session::new();
    session
        .set_session_instruction(SessionInstructionWrite {
            slot: slot.clone(),
            revision: InstructionRevision::new(3).expect("revision"),
            change: SessionInstructionChange::Activate {
                body: WORDS.to_owned(),
                content_sha256: None,
            },
        })
        .expect("set");
    session
        .apply_run_start_instructions(
            InstructionRunStart::FreshRun,
            InstructionLowering::MidConversation,
            None,
        )
        .expect("apply");
    let owner = Arc::new(Owner {
        session,
        principal,
        responsibility: standing.id.clone(),
        slot,
        readable: AtomicBool::new(true),
    });
    let WorkRegisterOutcome::Committed { receipt, .. } = service
        .propose_operator_instruction(
            meerkat::WorkAdmissionKey::new("operator-instruction").expect("key"),
            standing.id.clone(),
            named.responsibility_version,
            scope(),
            owner.as_ref(),
            &owner.slot,
        )
        .await
        .expect("proposed")
    else {
        panic!("expected a new proposal")
    };
    let proposal = receipt.proposal_id.expect("proposal");
    let bound = service
        .clone()
        .with_instruction_reader(Arc::new(Reader(owner.clone(), proposal.clone())));
    let mut params = json!({"responsibility_id":standing.id,"proposal_id":proposal,"ruling_id":standing.operative,
        "work_id":standing.work,"topic":"release.cut","namespace":"release","key":"notes"});
    let check_refusal = |response: RpcResponse, code: &str| {
        assert_eq!(error_parts(&response).2, refused(code));
    };
    check_refusal(
        router.dispatch(ask(&params)).await.expect("unbound"),
        "actor_required",
    );
    runtime.set_work_register_service(Some(liaison));
    check_refusal(
        router.dispatch(ask(&params)).await.expect("member"),
        "actor_required",
    );
    runtime.set_work_register_service(Some(bound.clone()));
    check_refusal(
        router.dispatch(ask(&params)).await.expect("silence"),
        "responsibility_not_found",
    );
    let approval = committed(
        "approve",
        rig.as_member("chair", 5)
            .input(
                rig.request(
                    WorkRegisterInput::rule(
                        standing.id.clone(),
                        receipt.responsibility_version,
                        proposal,
                        WorkVerdict::Approved,
                        "The chair's interpretation.",
                    )
                    .superseding(standing.operative),
                ),
            )
            .await,
    );
    params["ruling_id"] = json!(approval.ruling_id.as_ref().expect("ruling"));
    let response = router.dispatch(ask(&params)).await.expect("approved");
    let citation: meerkat_contracts::WorkRegisterCitation =
        serde_json::from_str(result_text(&response)).expect("citation");
    assert_eq!(citation.words, WORDS);
    assert_eq!(citation.body_bytes, WORDS.len() as u64);
    assert_eq!(citation.session_id, *owner.session.id());
    assert_eq!(citation.revision, "3");
    assert_eq!(citation.original_speaker, "unavailable");
    assert_eq!(citation.approval.statement, "The chair's interpretation.");
    for key in [
        "ruling_id",
        "work_id",
        "topic",
        "key",
        "namespace",
        "proposal_id",
        "responsibility_id",
    ] {
        let mut changed = params.clone();
        changed[key] = json!("other");
        check_refusal(
            router.dispatch(ask(&changed)).await.expect("mismatch"),
            "responsibility_not_found",
        );
    }
    for key in ["actor", "words", "session_id", "original_speaker", "source"] {
        let mut changed = params.clone();
        changed[key] = json!("forged");
        let (code, _, data) = error_parts(&router.dispatch(ask(&changed)).await.expect("invalid"));
        assert_eq!((code, data), (error::INVALID_PARAMS, None));
    }
    runtime.set_work_register_service(Some(service));
    check_refusal(
        router.dispatch(ask(&params)).await.expect("no source"),
        "responsibility_not_found",
    );
    runtime.set_work_register_service(Some(bound));
    owner.readable.store(false, Ordering::Relaxed);
    check_refusal(
        router.dispatch(ask(&params)).await.expect("lost read"),
        "responsibility_not_found",
    );
    assert!(
        read(&runtime, Some(json!({"work_id":standing.work})))
            .await
            .error
            .is_none()
    );

    // Restore access, then replace the ruling with one on an ordinary
    // proposal. Even identical words cannot carry the prior citation.
    owner.readable.store(true, Ordering::Relaxed);
    assert!(
        router
            .dispatch(ask(&params))
            .await
            .expect("restored")
            .error
            .is_none()
    );
    let replacement = committed(
        "ordinary proposal",
        rig.as_member("liaison", 3)
            .input(rig.request(WorkRegisterInput::propose(
                standing.id.clone(),
                approval.responsibility_version,
                scope(),
                WORDS,
            )))
            .await,
    );
    committed(
        "supersede",
        rig.as_member("chair", 5)
            .input(
                rig.request(
                    WorkRegisterInput::rule(
                        standing.id,
                        replacement.responsibility_version,
                        replacement.proposal_id.expect("ordinary proposal"),
                        WorkVerdict::Approved,
                        "Keep labels.",
                    )
                    .superseding(approval.ruling_id.expect("old ruling")),
                ),
            )
            .await,
    );
    check_refusal(
        router.dispatch(ask(&params)).await.expect("superseded"),
        "responsibility_not_found",
    );
}

#[cfg(feature = "workgraph")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn register_input_is_scoped_to_the_authenticated_tcp_connection() {
    use crate::{WorkRegisterAccess, WorkRegisterResolver};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};

    async fn call(socket: &mut BufReader<TcpStream>, method: &str, params: Value) -> Value {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let request = json!({"jsonrpc":"2.0", "id":id, "method": method, "params":params});
        socket
            .get_mut()
            .write_all(format!("{request}\n").as_bytes())
            .await
            .expect("send");
        let mut line = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            socket.read_line(&mut line),
        )
        .await
        .expect("timely answer")
        .expect("receive");
        let response: Value = serde_json::from_str(&line).expect("JSON-RPC response");
        assert_eq!(response["id"], id, "{response}");
        response
    }

    const READ: &str = "workgraph/register/read";
    const INPUT: &str = "workgraph/register/input";
    let temp = tempfile::TempDir::new().expect("temp dir");
    let runtime = runtime(&temp);
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let chair = rig.as_member("chair", 5);
    let reviewer = rig.as_member("reviewer", 1);
    runtime.set_work_register_service(Some(chair.clone()));
    let permitted = Arc::new(AtomicBool::new(true));
    let active = permitted.clone();
    let reader: WorkRegisterResolver =
        Arc::new(move || Some(WorkRegisterAccess::ReadOnly(chair.clone())));
    let writer: WorkRegisterResolver = Arc::new(move || {
        active
            .load(Ordering::Acquire)
            .then(|| WorkRegisterAccess::Participant(reviewer.clone()))
    });
    let connect = |resolver: Option<WorkRegisterResolver>| {
        let runtime = runtime.clone();
        async move {
            let config = Arc::new(meerkat_core::MemoryConfigStore::new(
                meerkat_core::Config::default(),
                meerkat_models::canonical(),
            ));
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
            let stream = TcpStream::connect(listener.local_addr().expect("address"))
                .await
                .expect("client");
            let (socket, _) = listener.accept().await.expect("accept");
            let server = match resolver {
                Some(resolve) => tokio::spawn(crate::serve_tcp_connection_with_register(
                    socket, runtime, config, resolve,
                )),
                None => tokio::spawn(crate::serve_tcp_connection(socket, runtime, config, None)),
            };
            (BufReader::new(stream), server)
        }
    };
    let (mut shared, stock_server) = connect(None).await;
    let (mut candidate, read_server) = connect(Some(reader)).await;
    let (mut client, write_server) = connect(Some(writer)).await;
    for socket in [&mut candidate, &mut client] {
        let unrelated = call(socket, "session/list", json!({})).await;
        assert_eq!(unrelated["error"]["code"], error::METHOD_NOT_FOUND);
    }
    let query = json!({"work_id":standing.work});
    let read = call(&mut client, READ, query.clone()).await;
    assert_eq!(read["result"]["reader_role"], "consulted", "{read}");
    assert_eq!(
        call(&mut candidate, READ, query.clone()).await["result"]["reader_role"],
        "decider"
    );
    let version = &read["result"]["responsibility"]["version"];
    let input = json!({"input_key":"review", "input":{
        "step":"propose", "responsibility_id":standing.id, "expected_version":version,
        "scope":["release.cut"], "question":"Do we need more time?"
    }});
    let refusal = "/error/data/work_register_refusal/code";
    for socket in [&mut shared, &mut candidate] {
        let denied = call(socket, INPUT, input.clone()).await;
        assert_eq!(
            denied.pointer(refusal),
            Some(&json!("actor_required")),
            "{denied}"
        );
    }
    let mut spoof = input.clone();
    spoof["input"]["actor"] = json!(party("chair", 5));
    let invalid = call(&mut client, INPUT, spoof).await;
    assert_eq!(invalid["error"]["code"], error::INVALID_PARAMS);
    assert!(invalid.pointer(refusal).is_none());
    let first = call(&mut client, INPUT, input.clone()).await;
    assert_eq!(first["result"]["outcome"], "committed", "{first}");
    let replay = call(&mut client, INPUT, input.clone()).await;
    assert_eq!(replay["result"]["outcome"], "replayed");
    assert_eq!(replay["result"]["receipt"], first["result"]["receipt"]);
    let mut changed = input.clone();
    changed["input"]["question"] = json!("Different question");
    assert_eq!(
        call(&mut client, INPUT, changed.clone()).await["result"]["outcome"],
        "conflict"
    );
    changed["input_key"] = json!("another");
    let stale = call(&mut client, INPUT, changed).await;
    assert_eq!(
        stale.pointer(refusal),
        Some(&json!("stale_register_version"))
    );
    let ruling = json!({"input_key":"rule", "input":{
        "step":"rule", "responsibility_id":standing.id,
        "expected_version":first["result"]["receipt"]["responsibility_version"],
        "proposal_id":first["result"]["receipt"]["proposal_id"],
        "verdict":"approved", "statement":"Hold."
    }});
    let refused = call(&mut client, INPUT, ruling).await;
    assert_eq!(
        refused.pointer(refusal),
        Some(&json!("not_the_decider")),
        "{refused}"
    );
    // A cached participant service cannot replay even its own receipt
    // after its seat is gone. A revoked login cannot inherit shared reads.
    rig.host.unseat("reviewer");
    let lost = call(&mut client, INPUT, input.clone()).await;
    assert_eq!(
        lost.pointer(refusal),
        Some(&json!("responsibility_not_found")),
        "{lost}"
    );
    permitted.store(false, Ordering::Release);
    for (method, params) in [(READ, query), (INPUT, input)] {
        let denied = call(&mut client, method, params).await;
        assert_eq!(
            denied.pointer(refusal),
            Some(&json!("actor_required")),
            "{denied}"
        );
    }
    drop((client, shared, candidate));
    for server in [stock_server, read_server, write_server] {
        server.await.expect("join").expect("clean EOF");
    }
}

/// The SDKs can launch this one-shot host with MEERKAT_REGISTER_RPC_FIXTURE
/// set to the RPC test binary. The test parent alone gets the secret for the
/// loopback stream. Read just that prefix, leaving all JSONL to the RPC server.
#[cfg(feature = "workgraph")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires an SDK test client"]
async fn register_input_sdk_fixture() {
    use std::io::Write as _;
    use tokio::io::AsyncReadExt as _;
    use tokio::time::{Duration, timeout};

    let temp = tempfile::TempDir::new().expect("temp dir");
    let runtime = runtime(&temp);
    let rig = Rig::new();
    let standing = rig.ruled_twice().await;
    let reviewer = rig.as_member("reviewer", 1);
    let read = reviewer
        .readback_in_seat(&standing.id)
        .await
        .expect("participant history");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let token = uuid::Uuid::new_v4();
    let description = json!({
        "address":listener.local_addr().expect("address").to_string(),
        "token":token,
        "work_id":standing.work,
        "responsibility_id":standing.id,
        "version":read.responsibility.version
    });
    println!("\nREGISTER_FIXTURE {description}");
    std::io::stdout().flush().expect("publish test connection");
    timeout(Duration::from_secs(30), async {
        let (mut socket, _) = listener.accept().await.expect("accept");
        drop(listener);
        let expected = format!("{token}\n");
        let mut prefix = vec![0; expected.len()];
        socket.read_exact(&mut prefix).await.expect("SDK handshake");
        assert!(prefix == expected.as_bytes(), "unknown fixture client");
        let config = Arc::new(meerkat_core::MemoryConfigStore::new(
            meerkat_core::Config::default(),
            meerkat_models::canonical(),
        ));
        crate::serve_tcp_connection_with_register(
            socket,
            runtime,
            config,
            Arc::new(move || Some(crate::WorkRegisterAccess::Participant(reviewer.clone()))),
        )
        .await
        .expect("serve the SDK client");
    })
    .await
    .expect("SDK fixture timeout");
}
