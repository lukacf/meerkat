//! Rows for the host's durable record of the responsibility register's two
//! host facts ([`crate::work_register_declaration`]) and the host's doors on
//! it ([`crate::rpc::work_register_methods`]).
//!
//! Every row runs on a real launch with real members and real seat changes.
//! What a mob answers is read from the mob's own answers
//! (`MobHandle::work_register_host_facts`), which is what a member's
//! register service asks. A restart is a second launch over the same state
//! directory: the mobs' stores are files under it, and the host's records
//! are a SQLite metadata store in a file beside them, opened anew by each
//! launch.
//!
//! The last two rows are of the register's tools on a member's surface
//! (`MobBootstrapSpec::with_member_work_register_tools`): a member's model
//! calls the tool in a turn of the member, and the rows judge what the
//! register's store holds afterwards.

#![allow(clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::{
    WorkDecisionGrantAnswer, WorkDecisionScope, WorkDecisionTopic, WorkDeclaredMobStanding,
    WorkGraphService, WorkItemId, WorkOrderParty, WorkOwnerKey, WorkProposal,
    WorkRegisterHostFacts as _, WorkRegisterSeatAnswer, WorkRegisterStore, WorkResponsibility,
    WorkRuling, WorkSuccessionAnswer, WorkSuccessionUseAnswer, WorkSuccessionUseRefusal,
};
use meerkat_client::types::LlmStream;
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::{Message, Provider, StopReason};
use meerkat_mob::{
    AgentIdentity, CommandAuthority, ControlScope, MobControlPrincipal, MobDefinition, MobHandle,
    MobId, MobRuntimeMode, SpawnMemberSpec,
};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use super::mob_entries_tests::{definition, set_of, shut_down};
use super::{StoredHost, UnifiedRuntime, known};
use crate::mob_composition_manifest::CompositionAuthority;
use crate::mob_handle_runtime::{MobBootstrapOptions, MobBootstrapSpec};
use crate::rpc::work_register_methods::{
    REGISTER_DECLARED_GET_METHOD, REGISTER_GRANT_DECLARE_METHOD, REGISTER_GRANT_WITHDRAW_METHOD,
    REGISTER_SUCCESSION_RECORD_METHOD, REGISTER_SUCCESSION_WITHDRAW_METHOD,
    WORK_REGISTER_HOST_MUTATE_METHODS, WORK_REGISTER_HOST_READ_METHODS, WORK_REGISTER_REFUSED_CODE,
};
use crate::runtime::{
    PersistentMetadataStore, RecordRetention, RuntimeOptions, SqliteMetadataStore,
};
use crate::work_register_declaration::{
    DECLARED_DOCUMENT, DeclarationOutcome, DeclarationRefusal, DeclaredRecord, DeclaredView,
    GrantRequest, HostedMobStandings, ReleasedRows, Standing, StoredBasis, SuccessionRequest,
};
use crate::workgraph_wiring::WorkGraphStores;
use crate::{DiscoverySpec, MetaConfig};

/// A host whose launches share one state directory and one file of host
/// records.
struct RegisterHost {
    stored: StoredHost,
    launch_id: MobId,
    records: PathBuf,
}

impl RegisterHost {
    fn new(tag: &str) -> Self {
        Self::of(definition(tag))
    }

    /// A host whose launch mob's workers have the WorkGraph tools.
    fn with_workgraph_tools(tag: &str) -> Self {
        let mob_id = format!("register-rows-{tag}-{}", uuid::Uuid::new_v4().simple());
        Self::of(
            MobDefinition::from_toml(&workers_with_workgraph_tools(&mob_id))
                .expect("a definition with one profile"),
        )
    }

    fn of(definition: MobDefinition) -> Self {
        let launch_id = definition.id.clone();
        let stored = StoredHost::of(definition);
        let records = stored
            .state_dir()
            .join("register-rows-host-records.sqlite3");
        Self {
            stored,
            launch_id,
            records,
        }
    }

    /// A launch over the state directory that speaks for its composition,
    /// with the host's records it opened. It has a WorkGraph, as a host
    /// that serves the register has.
    async fn launch(&self) -> (UnifiedRuntime, Arc<SqliteMetadataStore>) {
        self.launch_with(self.spec_over_workgraph().0).await
    }

    /// A candidate launch over the state directory.
    async fn candidate(&self) -> (UnifiedRuntime, Arc<SqliteMetadataStore>) {
        self.launch_with(
            self.spec_over_workgraph()
                .0
                .with_composition_authority(CompositionAuthority::NonAuthoritative),
        )
        .await
    }

    /// A launch over the state directory whose mobs have no WorkGraph.
    async fn launch_without_workgraph(&self) -> (UnifiedRuntime, Arc<SqliteMetadataStore>) {
        self.launch_with(self.stored.spec()).await
    }

    /// The spec of a launch over the state directory that composes its
    /// WorkGraph as a gateway does (the store in a file under the
    /// directory, the session builder's WorkGraph tools, the admission's
    /// lock beside the store). With it, the two stores of that WorkGraph,
    /// as this launch opened them.
    fn spec_over_workgraph(&self) -> (MobBootstrapSpec, WorkGraphStores) {
        let stores = WorkGraphStores::open(self.stored.state_dir())
            .expect("the WorkGraph store opens under the state directory");
        let workgraph = stores.service(self.launch_id.as_str());
        let (spec, _sessions, _machine, admission_slot) = self.stored.spec_over(|builder| {
            crate::workgraph_wiring::install_workgraph_tools(builder, &workgraph)
        });
        let spec = spec
            .with_workgraph_service(Some(workgraph))
            .with_workgraph_admission_slot(admission_slot)
            .with_workgraph_admission_sidecar(self.stored.state_dir());
        (spec, stores)
    }

    /// [`Self::launch`], whose members' model is `model`, and that offers
    /// its members the register's tools where `register_tools` says so.
    /// With it, the two stores of the launch's WorkGraph.
    async fn launch_over_workgraph(
        &self,
        model: &Arc<ToolCaller>,
        register_tools: bool,
    ) -> (UnifiedRuntime, Arc<SqliteMetadataStore>, WorkGraphStores) {
        let (spec, stores) = self.spec_over_workgraph();
        let members_model: Arc<ToolCaller> = Arc::clone(model);
        let members_model: Arc<dyn LlmClient> = members_model;
        let spec = spec
            .with_member_work_register_tools(register_tools.then(|| stores.register()))
            .with_options(MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(members_model),
            });
        let (host, records) = self.launch_with(spec).await;
        (host, records, stores)
    }

    /// A launch whose WorkGraph is `stores`' graph store injected bare, as
    /// an embedder with a backend of its own composes it
    /// (`attach_workgraph_tools_with_store`): the launch itself opens no
    /// WorkGraph store and has no register store. Its members' model is
    /// `model`, and it is handed the register store of `stores` only where
    /// `register_tools` says so.
    async fn launch_over_injected_store(
        &self,
        model: &Arc<ToolCaller>,
        stores: &WorkGraphStores,
        register_tools: bool,
    ) -> (UnifiedRuntime, Arc<SqliteMetadataStore>) {
        let (spec, _sessions, _machine, (workgraph, admission_slot)) =
            self.stored.spec_over(|builder| {
                crate::workgraph_wiring::attach_workgraph_tools_with_store(
                    builder,
                    stores.graph(),
                    self.launch_id.as_str(),
                )
            });
        let members_model: Arc<ToolCaller> = Arc::clone(model);
        let members_model: Arc<dyn LlmClient> = members_model;
        let spec = spec
            .with_workgraph_service(Some(workgraph))
            .with_workgraph_admission_slot(admission_slot)
            .with_member_work_register_tools(register_tools.then(|| stores.register()))
            .with_options(MobBootstrapOptions {
                allow_ephemeral_sessions: false,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(members_model),
            });
        self.launch_with(spec).await
    }

    async fn launch_with(
        &self,
        spec: MobBootstrapSpec,
    ) -> (UnifiedRuntime, Arc<SqliteMetadataStore>) {
        let records = Arc::new(
            SqliteMetadataStore::open(&self.records).expect("the host's records open in a file"),
        );
        let metadata: Arc<SqliteMetadataStore> = Arc::clone(&records);
        let host = Box::pin(UnifiedRuntime::bootstrap_with_options(
            spec,
            MetaConfig {
                modules: Vec::new(),
                discovery: DiscoverySpec {
                    namespace: self.launch_id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Vec::new(),
            Duration::from_secs(10),
            RuntimeOptions::default(),
            metadata,
        ))
        .await
        .expect("a runtime over a declared store in a state directory");
        (host, records)
    }
}

/// End a launch: the runtime shuts down, and its handles and its records
/// are dropped before the next launch opens them.
async fn end(host: UnifiedRuntime, records: Arc<SqliteMetadataStore>) {
    shut_down(&host, &[]).await;
    drop(host);
    drop(records);
}

/// One request on the host's stdio door, with its answer.
async fn door(host: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let request =
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    let answer = tokio::time::timeout(
        Duration::from_secs(40),
        crate::rpc::handle_unified_rpc_json(host, &request, Duration::from_secs(1), None, None),
    )
    .await
    .expect("the stdio dispatch answers in time");
    serde_json::from_str(&answer).expect("an answer in JSON")
}

/// Whether `answer` carries a result and no error.
fn served(answer: &Value) -> bool {
    answer.get("error").is_none() && answer.get("result").is_some()
}

/// Whether `answer` is the family's refusal of kind `kind`.
fn refused_as(answer: &Value, kind: &str) -> bool {
    answer["error"]["code"] == json!(WORK_REGISTER_REFUSED_CODE)
        && answer["error"]["data"]["kind"] == json!(kind)
}

/// Seat turn-driven members under `names` in the mob of `mob`.
async fn seat(mob: &MobHandle, names: &[&str]) {
    for name in names {
        let mut spec = SpawnMemberSpec::new("worker", *name);
        spec.runtime_mode = Some(MobRuntimeMode::TurnDriven);
        mob.spawn_spec(spec)
            .await
            .unwrap_or_else(|error| panic!("the mob seats {name}: {error}"));
    }
}

/// The member `name` of `mob`'s mob in the seat the mob gives it now.
async fn party_now(mob: &MobHandle, name: &str) -> WorkOrderParty {
    let key = meerkat_mob::lower_agent_identity_owner_key(mob.mob_id(), &AgentIdentity::from(name))
        .expect("a member's owner key");
    match mob.work_register_host_facts().member_seat(&key).await {
        WorkRegisterSeatAnswer::Seated(seat) => {
            WorkOrderParty::mob_member(key, seat).expect("a member in a seat")
        }
        other => panic!("the mob seats {name}: it answered {other:?}"),
    }
}

fn work(id: &str) -> WorkItemId {
    WorkItemId::new(id).expect("a work item id")
}

/// What a mob answers a party about a decision grant: the reference of the
/// grant it holds, that it holds none, or that what the answer stands on
/// could not be read. Three answers: "not known" is no refusal of the
/// right, and a row says which of the two it means.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GrantAnswer {
    Granted(String),
    NotGranted,
    NotKnown,
}

impl GrantAnswer {
    fn granted(reference: &str) -> Self {
        Self::Granted(reference.to_string())
    }
}

/// What the mob answers `party` for `topics` of the work item `item`.
async fn grant_answer(
    mob: &MobHandle,
    party: &WorkOrderParty,
    item: &str,
    topics: &[&str],
) -> GrantAnswer {
    let scope = WorkDecisionScope::new(
        topics
            .iter()
            .map(|topic| WorkDecisionTopic::new(*topic).expect("a topic")),
    )
    .expect("a scope");
    match mob
        .work_register_host_facts()
        .decision_grant(party, &work(item), &scope)
        .await
    {
        WorkDecisionGrantAnswer::Granted(grant) => {
            GrantAnswer::Granted(grant.reference.as_str().to_string())
        }
        WorkDecisionGrantAnswer::NotGranted => GrantAnswer::NotGranted,
        _ => GrantAnswer::NotKnown,
    }
}

/// What a mob answers about a succession: that the later party succeeds
/// the earlier one, that it does not, that a take-over used the row, or
/// that what the answer stands on could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SuccessionAnswer {
    Succeeds,
    DoesNotSucceed,
    Used,
    NotKnown,
}

/// What the mob answers about `later` succeeding `earlier` on `item`.
async fn succession_answer(
    mob: &MobHandle,
    item: &str,
    earlier: &WorkOrderParty,
    later: &WorkOrderParty,
) -> SuccessionAnswer {
    match mob
        .work_register_host_facts()
        .succession(&work(item), earlier, later)
        .await
    {
        WorkSuccessionAnswer::Succeeds { .. } => SuccessionAnswer::Succeeds,
        WorkSuccessionAnswer::DoesNotSucceed => SuccessionAnswer::DoesNotSucceed,
        WorkSuccessionAnswer::Used { .. } => SuccessionAnswer::Used,
        _ => SuccessionAnswer::NotKnown,
    }
}

/// The stored record, as the host's records hold it.
async fn stored_record(records: &SqliteMetadataStore) -> Option<String> {
    records
        .realm_document(DECLARED_DOCUMENT)
        .await
        .expect("the host's records are read")
}

fn party_json(party: &WorkOrderParty) -> Value {
    serde_json::to_value(party).expect("a party in its wire form")
}

const ITEM: &str = "register-rows-item-1";

#[tokio::test]
async fn member_grant_terms_are_checked_at_the_door_and_restored_for_the_same_seat() {
    let stored = RegisterHost::new("register-member-terms");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let terms = json!({
        "authority":{"kind":"delegated_agent","grant_ends_at":"2099-01-01T00:00:00Z"},
        "subject":{"kind":"agent","id":"ops/chair"},
        "duration":"once", "expires_at":null, "review_at":null,
    });
    let scoped = json!({
        "name":"budget", "member":"chair", "work_id":ITEM,
        "scope":{"topics":["budget"], "terms":terms},
    });
    let before = stored_record(&records).await;
    for value in [terms.clone(), Value::Null] {
        let mut sibling = scoped.clone();
        sibling["terms"] = value;
        for scope in [json!(["budget"]), scoped["scope"].clone()] {
            sibling["scope"] = scope;
            let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, sibling.clone()).await;
            assert_eq!(refused["error"]["code"], -32602, "{refused}");
            assert!(
                refused["error"]["message"]
                    .as_str()
                    .expect("error")
                    .contains("inside scope")
            );
        }
    }
    for (field, value) in [
        ("authority", json!({"kind":"host_declaration"})),
        ("authority", json!({"kind":"non_deciding_source"})),
        ("authority", json!({"kind":"agent_convention"})),
        ("duration", json!("unspecified")),
        ("review_at", json!("2000-01-01T00:00:00Z")),
        ("extra", json!(true)),
    ] {
        let mut bad = scoped.clone();
        bad["scope"]["terms"][field] = value;
        let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, bad).await;
        assert_eq!(refused["error"]["code"], -32602, "{refused}");
    }
    assert_eq!(stored_record(&records).await, before);

    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, scoped.clone()).await;
    assert_eq!(declared["result"]["grant"]["terms"], terms, "{declared}");
    assert_eq!(declared["result"]["grant"]["scope"], json!(["budget"]));
    let before = stored_record(&records).await;
    let replay = door(&host, REGISTER_GRANT_DECLARE_METHOD, scoped.clone()).await;
    assert_eq!(replay["result"]["outcome"], "unchanged", "{replay}");
    let mut changed = scoped;
    changed["scope"]["terms"]["duration"] = json!("standing");
    let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, changed).await;
    assert!(refused_as(&refused, "name_in_use"), "{refused}");
    let overlap = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({
            "name":"aaa", "member":"chair", "work_id":ITEM, "scope":["budget","headcount"],
        }),
    )
    .await;
    assert_eq!(overlap["error"]["code"], -32602, "{overlap}");
    assert_eq!(stored_record(&records).await, before);
    drop(mob);
    end(host, records).await;

    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    let view = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(view["result"]["grants"][0]["terms"], terms, "{view}");
    let scope =
        WorkDecisionScope::new([WorkDecisionTopic::new("budget").expect("topic")]).expect("scope");
    let answer = mob
        .work_register_host_facts()
        .decision_grant(&chair, &work(ITEM), &scope)
        .await;
    let WorkDecisionGrantAnswer::Granted(grant) = answer else {
        panic!("the grant survives a restart: {answer:?}");
    };
    assert_eq!(json!(grant.terms()), terms);
    assert_eq!(stored_record(&records).await, before);
    drop(mob);
    end(host, records).await;
}

/// A grant an operator declares on the host's door is answered by the mob
/// for the seat the member held at the request, and after a restart, the
/// member still in that seat, it is answered again with no request. A
/// declaration for a name nobody is seated under is refused and writes
/// nothing. A grant withdrawn before the restart is not answered after it.
/// Once the member was placed again, a restart declares nothing for the
/// seat it holds now and nothing for the one it left, the load leaves the
/// record byte for byte as it was, and the row reads not in force; an
/// operator's declaration for the new seat is then answered, under a new
/// generation.
#[tokio::test]
async fn a_declared_grant_is_declared_at_a_restart_only_for_the_seat_it_was_declared_for() {
    let stored = RegisterHost::new("register-grant");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "clerk", "mover"]).await;
    let chair = party_now(&mob, "chair").await;
    let clerk = party_now(&mob, "clerk").await;
    let mover = party_now(&mob, "mover").await;
    let budget = json!({
        "name": "budget",
        "member": "chair",
        "work_id": ITEM,
        "scope": ["headcount", "budget"],
    });

    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert!(served(&declared), "the host declares the grant: {declared}");
    assert_eq!(
        declared["result"]["outcome"],
        json!("applied"),
        "{declared}"
    );
    assert_eq!(
        declared["result"]["grant"]["reference"],
        json!("budget@1"),
        "{declared}"
    );
    assert_eq!(
        declared["result"]["grant"]["seat"]["member_generation"],
        json!(chair.seat().expect("a seat").member_generation),
        "the grant records the seat the chair holds: {declared}"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::granted("budget@1"),
        "the mob answers the declared grant for the chair's seat"
    );
    let again = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert_eq!(again["result"]["outcome"], json!("unchanged"), "{again}");

    // The name stands for the chair: another authority under it is refused
    // and writes nothing.
    let before = stored_record(&records).await;
    let taken = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({"name": "budget", "member": "clerk", "work_id": ITEM, "scope": ["budget"]}),
    )
    .await;
    assert!(refused_as(&taken, "name_in_use"), "{taken}");
    assert_eq!(stored_record(&records).await, before);
    assert_eq!(
        grant_answer(&mob, &clerk, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "the mob read its table, and no row gives the clerk the right"
    );

    // Nobody is seated under the name: refused, and nothing is written.
    let before = stored_record(&records).await;
    let nobody = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({"name": "ghost", "member": "nobody", "work_id": ITEM, "scope": ["budget"]}),
    )
    .await;
    assert!(refused_as(&nobody, "member_not_seated"), "{nobody}");
    assert_eq!(stored_record(&records).await, before);

    // A second grant, withdrawn before the restart.
    let headroom = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({"name": "headroom", "member": "clerk", "work_id": ITEM, "scope": ["budget"]}),
    )
    .await;
    assert!(served(&headroom), "{headroom}");
    assert!(
        matches!(
            grant_answer(&mob, &clerk, ITEM, &["budget"]).await,
            GrantAnswer::Granted(_)
        ),
        "the clerk's grant is answered while it is declared"
    );
    let withdrawn = door(
        &host,
        REGISTER_GRANT_WITHDRAW_METHOD,
        json!({"name": "headroom"}),
    )
    .await;
    assert_eq!(withdrawn["result"]["withdrawn"], json!(true), "{withdrawn}");
    assert_eq!(
        grant_answer(&mob, &clerk, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "a withdrawn grant is not granted: the table holds the image without it"
    );
    let withdrawn = door(
        &host,
        REGISTER_GRANT_WITHDRAW_METHOD,
        json!({"name": "headroom"}),
    )
    .await;
    assert_eq!(
        withdrawn["result"]["withdrawn"],
        json!(false),
        "{withdrawn}"
    );

    // A third grant, whose member is placed again before the restart: the
    // seat the grant was declared for ends.
    let moving = json!({"name": "moving", "member": "mover", "work_id": ITEM, "scope": ["budget"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, moving.clone()).await;
    assert!(served(&declared), "{declared}");
    let first_reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    assert_eq!(
        grant_answer(&mob, &mover, ITEM, &["budget"]).await,
        GrantAnswer::granted(&first_reference)
    );
    mob.respawn(AgentIdentity::from("mover"), None)
        .await
        .expect("the mover is placed again");
    let placed_again = party_now(&mob, "mover").await;
    assert_ne!(placed_again, mover, "the mover holds another seat");
    let before = stored_record(&records).await;
    drop(mob);
    end(host, records).await;

    // A restart.
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    assert_eq!(
        party_now(&mob, "chair").await,
        chair,
        "the restart kept the chair's seat"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::granted("budget@1"),
        "after a restart the recorded grant is answered with no request"
    );
    assert_eq!(
        grant_answer(&mob, &clerk, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "a grant withdrawn before the restart stays withdrawn"
    );
    let now = party_now(&mob, "mover").await;
    assert_ne!(
        now, mover,
        "the mover is in a later seat than the recorded one"
    );
    assert_eq!(
        grant_answer(&mob, &now, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "a restart grants nothing to the seat the member holds now: no row is pinned to it"
    );
    assert_eq!(
        grant_answer(&mob, &mover, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "nor to the seat it left: that seat is known to have ended"
    );
    assert_eq!(
        stored_record(&records).await,
        before,
        "a load writes nothing to the record"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["kept"], json!("durable"), "{read}");
    let rows = read["result"]["grants"].as_array().expect("the grant rows");
    let standing_of = |name: &str| {
        rows.iter()
            .find(|row| row["name"] == json!(name))
            .map(|row| (row["standing"].clone(), row["reason"].clone()))
    };
    assert_eq!(rows.len(), 2, "{read}");
    assert_eq!(
        standing_of("budget"),
        Some((json!("in_force"), Value::Null)),
        "{read}"
    );
    assert_eq!(
        standing_of("moving"),
        Some((json!("not_in_force"), json!("seat_ended"))),
        "{read}"
    );

    // The operator declares the grant for the seat the mover holds now.
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, moving).await;
    assert_eq!(
        declared["result"]["outcome"],
        json!("applied"),
        "{declared}"
    );
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    assert_ne!(reference, first_reference, "a new generation: {declared}");
    assert_eq!(
        grant_answer(&mob, &now, ITEM, &["budget"]).await,
        GrantAnswer::granted(&reference),
        "the grant declared for the new seat is answered for it"
    );
    drop(mob);
    end(host, records).await;
}

/// The host's record of a succession: for one work item, an earlier party
/// and a later member in the seat it held at the request. The mob answers
/// exactly those two parties, also after a restart; a succession recorded
/// because the earlier seat ended is recorded again at a restart on the
/// mob's own record of that end, for a member that was placed again and for
/// one that was retired; one whose earlier seat still stands is refused and
/// leaves the record byte for byte as it was. A withdrawn succession stays
/// withdrawn, and after the later member was placed again a restart
/// records nothing for the seat it holds now.
#[tokio::test]
async fn a_recorded_succession_is_recorded_at_a_restart_only_for_the_seats_it_names() {
    let stored = RegisterHost::new("register-succession");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["liaison", "heir", "temp", "mover"]).await;
    let liaison = party_now(&mob, "liaison").await;
    let heir = party_now(&mob, "heir").await;
    let temp = party_now(&mob, "temp").await;
    let mover = party_now(&mob, "mover").await;

    // The host moved the work: the earlier party may still be seated.
    let moved = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "moved-item",
            "earlier": party_json(&liaison),
            "later_member": "heir",
            "basis": "work_moved",
        }),
    )
    .await;
    assert!(served(&moved), "the host records the succession: {moved}");
    assert_eq!(
        moved["result"]["succession"]["earlier"],
        party_json(&liaison)
    );
    assert_eq!(
        succession_answer(&mob, "moved-item", &liaison, &heir).await,
        SuccessionAnswer::Succeeds
    );
    assert_eq!(
        succession_answer(&mob, "moved-item", &heir, &liaison).await,
        SuccessionAnswer::DoesNotSucceed,
        "the record names one earlier and one later party"
    );
    // The same succession on the basis that the earlier seat ended is
    // judged on that basis first: the liaison's seat stands.
    let other_basis = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "moved-item",
            "earlier": party_json(&liaison),
            "later_member": "heir",
            "basis": "seat_ended",
        }),
    )
    .await;
    assert!(
        refused_as(&other_basis, "earlier_seat_not_ended"),
        "{other_basis}"
    );

    // A seat that still stands has not ended: refused, nothing written.
    let before = stored_record(&records).await;
    let standing = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "ended-item",
            "earlier": party_json(&heir),
            "later_member": "liaison",
            "basis": "seat_ended",
        }),
    )
    .await;
    assert!(
        refused_as(&standing, "earlier_seat_not_ended"),
        "{standing}"
    );
    assert_eq!(stored_record(&records).await, before);
    assert_eq!(
        succession_answer(&mob, "ended-item", &heir, &liaison).await,
        SuccessionAnswer::DoesNotSucceed
    );

    // The liaison is placed again: its earlier seat has ended, and the liaison in
    // its new seat succeeds it.
    mob.respawn(AgentIdentity::from("liaison"), None)
        .await
        .expect("the liaison is placed again");
    let liaison_again = party_now(&mob, "liaison").await;
    let ended = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "ended-item",
            "earlier": party_json(&liaison),
            "later_member": "liaison",
            "basis": "seat_ended",
        }),
    )
    .await;
    assert!(served(&ended), "{ended}");
    assert_eq!(
        succession_answer(&mob, "ended-item", &liaison, &liaison_again).await,
        SuccessionAnswer::Succeeds
    );
    // The same succession with another basis is refused while it stands,
    // and writes nothing.
    let before = stored_record(&records).await;
    let other_basis = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "ended-item",
            "earlier": party_json(&liaison),
            "later_member": "liaison",
            "basis": "work_moved",
        }),
    )
    .await;
    assert!(
        refused_as(&other_basis, "already_recorded"),
        "{other_basis}"
    );
    assert_eq!(stored_record(&records).await, before);

    // A member that is retired: its seat ends once the retirement is on the
    // mob's record.
    mob.retire(AgentIdentity::from("temp"))
        .await
        .expect("the temp is retired");
    let retired = json!({
        "work_id": "retired-item",
        "earlier": party_json(&temp),
        "later_member": "heir",
        "basis": "seat_ended",
    });
    let mut recorded = door(&host, REGISTER_SUCCESSION_RECORD_METHOD, retired.clone()).await;
    for _ in 0..200 {
        if !refused_as(&recorded, "earlier_seat_not_ended")
            && !refused_as(&recorded, "roster_changing")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        recorded = door(&host, REGISTER_SUCCESSION_RECORD_METHOD, retired.clone()).await;
    }
    assert!(
        served(&recorded),
        "a succession to the work of a retired member is recorded once its seat ended: {recorded}"
    );
    assert_eq!(
        succession_answer(&mob, "retired-item", &temp, &heir).await,
        SuccessionAnswer::Succeeds
    );

    // One more, withdrawn before the restart.
    let gone = json!({
        "work_id": "withdrawn-item",
        "earlier": party_json(&liaison),
        "later_member": "heir",
        "basis": "work_moved",
    });
    let recorded = door(&host, REGISTER_SUCCESSION_RECORD_METHOD, gone.clone()).await;
    assert!(served(&recorded), "{recorded}");
    let mut withdraw = gone;
    withdraw.as_object_mut().expect("an object").remove("basis");
    let withdrawn = door(&host, REGISTER_SUCCESSION_WITHDRAW_METHOD, withdraw).await;
    assert_eq!(withdrawn["result"]["withdrawn"], json!(true), "{withdrawn}");
    assert_eq!(
        succession_answer(&mob, "withdrawn-item", &liaison, &heir).await,
        SuccessionAnswer::DoesNotSucceed
    );

    // And one whose later member is placed again before the restart: the
    // seat the record names for it ends.
    let stale = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": "stale-item",
            "earlier": party_json(&liaison),
            "later_member": "mover",
            "basis": "work_moved",
        }),
    )
    .await;
    assert!(served(&stale), "{stale}");
    assert_eq!(
        succession_answer(&mob, "stale-item", &liaison, &mover).await,
        SuccessionAnswer::Succeeds
    );
    mob.respawn(AgentIdentity::from("mover"), None)
        .await
        .expect("the mover is placed again");
    let before = stored_record(&records).await;
    drop(mob);
    end(host, records).await;

    // A restart.
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    assert_eq!(
        succession_answer(&mob, "moved-item", &liaison, &heir).await,
        SuccessionAnswer::Succeeds,
        "after a restart the recorded succession is answered with no request"
    );
    assert_eq!(
        succession_answer(&mob, "ended-item", &liaison, &liaison_again).await,
        SuccessionAnswer::Succeeds,
        "the end of a seat the member left is on the mob's record after a restart"
    );
    assert_eq!(
        succession_answer(&mob, "retired-item", &temp, &heir).await,
        SuccessionAnswer::Succeeds,
        "the end of a retired member's seat is on the mob's record after a restart"
    );
    assert_eq!(
        succession_answer(&mob, "withdrawn-item", &liaison, &heir).await,
        SuccessionAnswer::DoesNotSucceed,
        "a succession withdrawn before the restart stays withdrawn"
    );
    let mover_now = party_now(&mob, "mover").await;
    assert_ne!(mover_now, mover);
    assert_eq!(
        succession_answer(&mob, "stale-item", &liaison, &mover_now).await,
        SuccessionAnswer::DoesNotSucceed,
        "a restart gives nothing to the seat the later member holds now: no row names it"
    );
    assert_eq!(
        succession_answer(&mob, "stale-item", &liaison, &mover).await,
        SuccessionAnswer::DoesNotSucceed,
        "nor to the seat it left: that seat is known to have ended"
    );
    assert_eq!(
        stored_record(&records).await,
        before,
        "a load writes nothing to the record"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    let rows = read["result"]["successions"]
        .as_array()
        .expect("the succession rows");
    let standing_of = |item: &str| {
        rows.iter()
            .find(|row| row["work_id"] == json!(item))
            .map(|row| (row["standing"].clone(), row["reason"].clone()))
    };
    assert_eq!(
        standing_of("stale-item"),
        Some((json!("not_in_force"), json!("seat_ended"))),
        "{read}"
    );
    assert_eq!(
        standing_of("ended-item"),
        Some((json!("in_force"), Value::Null)),
        "{read}"
    );
    assert_eq!(standing_of("withdrawn-item"), None, "{read}");
    drop(mob);
    end(host, records).await;
}

/// Have `host`'s mob set unload its idle mobs until `mob_id` is known to it
/// and not loaded.
async fn put_to_sleep(host: &UnifiedRuntime, mob_id: &MobId) {
    for _ in 0..300 {
        set_of(host).unload_idle_mobs_for_tests().await;
        let now = known(host).await;
        if now.not_loaded.contains(mob_id) && !now.loaded.contains(mob_id) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the mob set did not unload the idle mob {mob_id}");
}

/// The handle of the mob `mob_id` as a request that names it resolves it.
async fn resolved(host: &UnifiedRuntime, mob_id: &MobId) -> MobHandle {
    host.resolve_mob(Some(mob_id))
        .await
        .expect("a request that names the mob resolves it")
        .mob_handle()
}

fn hosted_config(mob_id: &str) -> String {
    format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n[profiles.worker.tools]\ncomms = true\n"
    )
}

/// A grant declared on a mob the host serves beside its launch mob is
/// declared at every load of that mob: after the mob set unloaded the idle
/// mob, the request that loads it again finds the grant answered. A
/// candidate launch over the same state directory declares nothing, refuses
/// a declaration and leaves the record byte for byte as it was; the next
/// launch that speaks for its composition declares the grant again.
#[tokio::test]
async fn a_hosted_mobs_grant_is_declared_at_each_load_and_by_no_candidate_launch() {
    let stored = RegisterHost::new("register-hosted");
    let (host, records) = stored.launch().await;
    let second = format!("register-rows-second-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    let desk = {
        let mob = resolved(&host, &second_id).await;
        seat(&mob, &["desk"]).await;
        party_now(&mob, "desk").await
    };
    let declare = json!({
        "mob_id": second,
        "name": "triage",
        "member": "desk",
        "work_id": ITEM,
        "scope": ["priority"],
    });
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, declare.clone()).await;
    assert!(served(&declared), "{declared}");
    assert_eq!(declared["result"]["grant"]["mob_id"], json!(second));
    // The launch mob holds nothing by a grant declared on another mob.
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["grants"], json!([]), "{read}");

    // An unload and a load in one launch.
    put_to_sleep(&host, &second_id).await;
    let read = door(
        &host,
        REGISTER_DECLARED_GET_METHOD,
        json!({ "mob_id": second }),
    )
    .await;
    assert_eq!(
        read["result"]["grants"][0]["standing"],
        json!("in_force"),
        "the load of the mob declared its recorded grant: {read}"
    );
    {
        let mob = resolved(&host, &second_id).await;
        assert_eq!(
            grant_answer(&mob, &desk, ITEM, &["priority"]).await,
            GrantAnswer::granted("triage@1")
        );
    }
    let before = stored_record(&records).await;
    end(host, records).await;

    // A candidate launch declares nothing and writes nothing. It answered
    // that it does not speak, so its load holds an image with no row: the
    // grant is not granted, which is not "not known".
    let (candidate, records) = stored.candidate().await;
    let read = door(
        &candidate,
        REGISTER_DECLARED_GET_METHOD,
        json!({ "mob_id": second }),
    )
    .await;
    assert_eq!(read["result"]["declares"], json!(false), "{read}");
    assert_eq!(
        (
            &read["result"]["grants"][0]["standing"],
            &read["result"]["grants"][0]["reason"]
        ),
        (&json!("not_in_force"), &json!("candidate_launch")),
        "{read}"
    );
    {
        let mob = resolved(&candidate, &second_id).await;
        assert_eq!(
            grant_answer(&mob, &desk, ITEM, &["priority"]).await,
            GrantAnswer::NotGranted
        );
    }
    for method in WORK_REGISTER_HOST_MUTATE_METHODS {
        let answer = door(&candidate, method, declare.clone()).await;
        assert!(
            answer.get("error").is_some(),
            "a candidate launch refuses {method}: {answer}"
        );
    }
    assert_eq!(stored_record(&records).await, before);
    end(candidate, records).await;

    // The next launch that speaks for its composition declares it again.
    let (host, records) = stored.launch().await;
    {
        let mob = resolved(&host, &second_id).await;
        assert_eq!(
            grant_answer(&mob, &desk, ITEM, &["priority"]).await,
            GrantAnswer::granted("triage@1")
        );
    }
    assert_eq!(
        stored_record(&records).await,
        before,
        "a start and a load with every incarnation standing write nothing"
    );
    shut_down(&host, &[&second_id]).await;
    drop(host);
    drop(records);
}

/// The rows of a mob the host destroys leave the host's record at the
/// destroy: no door reaches a mob the host serves no more, and its rows
/// would count against the limits of every other mob's. A mob created
/// under the id is another mob and starts with none. Where rows of the
/// earlier mob are still in the record (a release whose write did not
/// land), the next load of the later mob takes them out: whoever sits under
/// the member's name in the later mob holds nothing by them, and an
/// operator's declaration for that member's seat in the later mob is
/// answered under a new generation.
#[tokio::test]
async fn a_destroyed_mobs_rows_leave_the_record_and_bind_no_mob_created_under_its_id() {
    let stored = RegisterHost::new("register-recreated");
    let (host, records) = stored.launch().await;
    let second = format!("register-rows-again-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    let desk = {
        let mob = resolved(&host, &second_id).await;
        seat(&mob, &["desk", "heir"]).await;
        party_now(&mob, "desk").await
    };
    let declare = json!({
        "mob_id": second,
        "name": "triage",
        "member": "desk",
        "work_id": ITEM,
        "scope": ["priority"],
    });
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, declare.clone()).await;
    assert!(served(&declared), "{declared}");
    let first_reference = declared["result"]["grant"]["reference"].clone();
    let recorded = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "mob_id": second,
            "work_id": ITEM,
            "earlier": party_json(&desk),
            "later_member": "heir",
            "basis": "work_moved",
        }),
    )
    .await;
    assert!(served(&recorded), "{recorded}");
    // A grant of the launch mob stays where it is through all of it.
    {
        let mob = host.mob_handle();
        seat(&mob, &["chair"]).await;
    }
    let kept = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({ "name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"] }),
    )
    .await;
    assert!(served(&kept), "{kept}");
    let with_the_earlier_mobs_rows = stored_record(&records)
        .await
        .expect("the record holds the rows");
    assert_eq!(rows_of(&with_the_earlier_mobs_rows, &second), 2);

    // The host destroys the mob.
    let destroyed = destroy_the_mob(&host, &second).await;
    assert!(served(&destroyed), "the host destroys the mob: {destroyed}");
    let after_the_destroy = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(
        rows_of(&after_the_destroy, &second),
        0,
        "the destroyed mob's rows left the record: {after_the_destroy}"
    );
    assert_eq!(
        rows_of(&after_the_destroy, stored.launch_id.as_str()),
        1,
        "the launch mob's row stays: {after_the_destroy}"
    );

    // A mob created under the id starts with none.
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "a mob is created under the id: {made}");
    let mob = resolved(&host, &second_id).await;
    seat(&mob, &["desk"]).await;
    let desk_of_the_later_mob = party_now(&mob, "desk").await;
    assert_ne!(desk_of_the_later_mob, desk);
    let read = door(
        &host,
        REGISTER_DECLARED_GET_METHOD,
        json!({ "mob_id": second }),
    )
    .await;
    assert_eq!(read["result"]["grants"], json!([]), "{read}");
    assert_eq!(read["result"]["successions"], json!([]), "{read}");

    // The earlier mob's rows are in the record again, as a release whose
    // write did not land leaves them (put back into the record as it stands
    // now). The next load of the later mob reads that another incarnation
    // stands under the id and takes them out: they are declared for nobody
    // in between and bind nobody after it.
    drop(mob);
    let with_the_rows_again = with_rows_put_back(
        &stored_record(&records)
            .await
            .expect("the record is still there"),
        &with_the_earlier_mobs_rows,
        &second,
    );
    assert_eq!(rows_of(&with_the_rows_again, &second), 2);
    records
        .set_realm_document(DECLARED_DOCUMENT, Some(&with_the_rows_again))
        .await
        .expect("the record is replaced");
    put_to_sleep(&host, &second_id).await;
    let mob = resolved(&host, &second_id).await;
    assert_eq!(
        party_now(&mob, "desk").await,
        desk_of_the_later_mob,
        "the load kept the desk's seat"
    );
    assert_eq!(
        grant_answer(&mob, &desk_of_the_later_mob, ITEM, &["priority"]).await,
        GrantAnswer::NotGranted,
        "a load of the later mob declares nothing by the earlier mob's row"
    );
    let after_the_load = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(
        rows_of(&after_the_load, &second),
        0,
        "the load of the later mob took the earlier mob's rows out: {after_the_load}"
    );
    assert_eq!(
        rows_of(&after_the_load, stored.launch_id.as_str()),
        1,
        "the launch mob's row stays: {after_the_load}"
    );
    let read = door(
        &host,
        REGISTER_DECLARED_GET_METHOD,
        json!({ "mob_id": second }),
    )
    .await;
    assert_eq!(read["result"]["grants"], json!([]), "{read}");
    assert_eq!(read["result"]["successions"], json!([]), "{read}");

    // The operator declares the grant for the later mob's member.
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, declare).await;
    assert_eq!(
        declared["result"]["outcome"],
        json!("applied"),
        "{declared}"
    );
    assert_ne!(
        declared["result"]["grant"]["reference"], first_reference,
        "a new generation: {declared}"
    );
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    assert_eq!(
        grant_answer(&mob, &desk_of_the_later_mob, ITEM, &["priority"]).await,
        GrantAnswer::Granted(reference),
        "the grant declared for the later mob's member is answered for it"
    );
    drop(mob);
    shut_down(&host, &[&second_id]).await;
    drop(host);
    drop(records);
}

/// A stored record this release did not write (it holds a member this
/// release does not know) gives a load no image, so the mob answers "not
/// known" and not "no grant"; it is shown as unreadable, refuses every
/// change, and is left byte for byte as it is.
#[tokio::test]
async fn a_record_this_release_cannot_read_declares_nothing_and_is_left_as_it_is() {
    let stored = RegisterHost::new("register-unreadable");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let budget = json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert!(served(&declared), "{declared}");
    drop(mob);
    end(host, records).await;

    // A later release wrote a member into the record.
    let records = SqliteMetadataStore::open(&stored.records).expect("the host's records");
    let mut written: Value =
        serde_json::from_str(&stored_record(&records).await.expect("a stored record"))
            .expect("the stored record is JSON");
    written["grants"][0]["every_seat"] = json!(true);
    let foreign = written.to_string();
    records
        .set_realm_document(DECLARED_DOCUMENT, Some(&foreign))
        .await
        .expect("the record is replaced");
    drop(records);

    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "a record that cannot be read gives the load no image"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert!(
        read["result"]["unreadable"]
            .as_str()
            .is_some_and(|why| why.contains("every_seat")),
        "{read}"
    );
    assert_eq!(read["result"]["grants"], json!([]), "{read}");
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget).await;
    assert!(refused_as(&declared, "record_unreadable"), "{declared}");
    let withdrawn = door(
        &host,
        REGISTER_GRANT_WITHDRAW_METHOD,
        json!({"name": "budget"}),
    )
    .await;
    assert!(refused_as(&withdrawn, "record_unreadable"), "{withdrawn}");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown
    );
    assert_eq!(stored_record(&records).await, Some(foreign));
    drop(mob);
    end(host, records).await;
}

/// A stored record that goes back under a live host (no document where
/// there was one, or an earlier revision) is no record of this run: it is
/// shown as unreadable, lists no row, refuses every change and is left as
/// it is, and the mob answers "not known". Once the record is again at the
/// revision the run read before, it reads, and the grant is answered with
/// no request about it.
#[tokio::test]
async fn a_stored_record_that_goes_back_under_a_live_host_is_not_readable_until_it_is_back() {
    let stored = RegisterHost::new("register-goes-back");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "clerk"]).await;
    let chair = party_now(&mob, "chair").await;
    let budget = json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget).await;
    assert!(served(&declared), "{declared}");
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    let at_the_first = stored_record(&records).await.expect("a stored record");
    let notes = json!({"name": "notes", "member": "clerk", "work_id": ITEM, "scope": ["notes"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, notes.clone()).await;
    assert!(served(&declared), "{declared}");
    let at_the_second = stored_record(&records).await.expect("a stored record");

    for behind in [None, Some(at_the_first.as_str())] {
        records
            .set_realm_document(DECLARED_DOCUMENT, behind)
            .await
            .expect("the record is replaced");
        let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
        assert!(
            read["result"]["unreadable"]
                .as_str()
                .is_some_and(|why| why.contains("behind")),
            "{read}"
        );
        assert_eq!(read["result"]["grants"], json!([]), "{read}");
        assert_eq!(
            grant_answer(&mob, &chair, ITEM, &["budget"]).await,
            GrantAnswer::NotKnown,
            "a record that is behind the run gives the load no image"
        );
        let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, notes.clone()).await;
        assert!(refused_as(&refused, "record_unreadable"), "{refused}");
        let withdrawn = door(
            &host,
            REGISTER_GRANT_WITHDRAW_METHOD,
            json!({"name": "budget"}),
        )
        .await;
        assert!(refused_as(&withdrawn, "record_unreadable"), "{withdrawn}");
        assert_eq!(
            stored_record(&records).await.as_deref(),
            behind,
            "the record is left as it is"
        );
    }

    // The record is where the run read it before.
    records
        .set_realm_document(DECLARED_DOCUMENT, Some(&at_the_second))
        .await
        .expect("the record is replaced");
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["unreadable"], Value::Null, "{read}");
    assert_eq!(
        read["result"]["grants"].as_array().map(Vec::len),
        Some(2),
        "{read}"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );
    drop(mob);
    end(host, records).await;
}

/// A record whose writes fail on demand: the next `fail` writes answer an
/// error, and whether each of them lands anyway is `lands`. Where `blind`
/// is set, the read that follows a write that failed answers an error too,
/// once. It counts its reads.
#[derive(Default)]
struct FlakyRecord {
    text: std::sync::Mutex<Option<String>>,
    fail: AtomicUsize,
    lands: AtomicBool,
    blind: AtomicBool,
    next_read_fails: AtomicBool,
    reads: AtomicUsize,
}

struct Flaky(Arc<FlakyRecord>);

#[async_trait::async_trait]
impl DeclaredRecord for Flaky {
    fn retention(&self) -> Option<RecordRetention> {
        Some(RecordRetention::Durable)
    }

    async fn read(&self) -> Result<Option<String>, String> {
        self.0.reads.fetch_add(1, Ordering::SeqCst);
        if self.0.next_read_fails.swap(false, Ordering::SeqCst) {
            return Err("the store did not answer".to_string());
        }
        Ok(self
            .0
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }

    async fn write(&self, document: &str) -> Result<(), String> {
        let failing = self
            .0
            .fail
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok();
        if !failing || self.0.lands.load(Ordering::SeqCst) {
            *self
                .0
                .text
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(document.to_string());
        }
        if failing {
            if self.0.blind.load(Ordering::SeqCst) {
                self.0.next_read_fails.store(true, Ordering::SeqCst);
            }
            Err("the store did not answer".to_string())
        } else {
            Ok(())
        }
    }
}

/// A record whose writes wait at a gate: a write that is under way is
/// counted, and its store call ends once the gate is opened.
struct Gated {
    inner: Flaky,
    gate: Arc<tokio::sync::Semaphore>,
    under_way: Arc<AtomicUsize>,
}

#[async_trait::async_trait]
impl DeclaredRecord for Gated {
    fn retention(&self) -> Option<RecordRetention> {
        self.inner.retention()
    }

    async fn read(&self) -> Result<Option<String>, String> {
        self.inner.read().await
    }

    async fn write(&self, document: &str) -> Result<(), String> {
        self.under_way.fetch_add(1, Ordering::SeqCst);
        let passed = self
            .gate
            .acquire()
            .await
            .map_err(|closed| closed.to_string())?;
        drop(passed);
        self.inner.write(document).await
    }
}

/// What stands under each mob's id, as a row says it: "not known" for a mob
/// the row says nothing of.
#[derive(Default)]
struct SaidStandings(std::sync::Mutex<std::collections::BTreeMap<String, WorkDeclaredMobStanding>>);

impl SaidStandings {
    fn say(&self, mob_id: &str, standing: WorkDeclaredMobStanding) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(mob_id.to_string(), standing);
    }
}

#[async_trait::async_trait]
impl HostedMobStandings for SaidStandings {
    async fn standing_of(&self, mob_id: &str) -> WorkDeclaredMobStanding {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(mob_id)
            .copied()
            .unwrap_or(WorkDeclaredMobStanding::NotKnown)
    }
}

/// The request of the grant `budget` for the member `member`.
fn budget_for(member: &str) -> GrantRequest {
    GrantRequest {
        name: "budget".to_string(),
        member: member.to_string(),
        work: ITEM.to_string(),
        topics: vec!["budget".to_string()],
        terms: None,
    }
}

/// The grants of a view by name, each with how it stands.
fn grants_of(view: &DeclaredView) -> Vec<(&str, Standing)> {
    view.grants
        .iter()
        .map(|(row, standing)| (row.name.as_str(), *standing))
        .collect()
}

/// The rows the stored record `document` holds for the mob `mob`.
fn rows_of(document: &str, mob: &str) -> usize {
    let document: Value = serde_json::from_str(document).expect("the record is JSON");
    ["grants", "successions"]
        .iter()
        .flat_map(|kind| document[*kind].as_array().cloned().unwrap_or_default())
        .filter(|row| row["mob"] == json!(mob))
        .count()
}

/// The stored record `now` with the rows `earlier` held for the mob `mob`
/// in it again, at the record's next revision: a record's revision does not
/// go back, so rows a release took out are put back into the record as it
/// stands and not by storing an earlier text of it.
fn with_rows_put_back(now: &str, earlier: &str, mob: &str) -> String {
    let earlier: Value = serde_json::from_str(earlier).expect("the record is JSON");
    let mut now: Value = serde_json::from_str(now).expect("the record is JSON");
    for kind in ["grants", "successions"] {
        let again: Vec<Value> = earlier[kind]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row["mob"] == json!(mob))
            .collect();
        now[kind]
            .as_array_mut()
            .expect("the record holds a list of each kind")
            .extend(again);
    }
    let revision = now["revision"].as_u64().expect("a revision");
    now["revision"] = json!(revision.saturating_add(1));
    now.to_string()
}

/// Have the host destroy the mob `mob_id`. A destroy that still waits for
/// the mob's handles to go says so and is asked again.
async fn destroy_the_mob(host: &UnifiedRuntime, mob_id: &str) -> Value {
    let mut destroyed = door(host, "meta/mobs/destroy", json!({ "mob_id": mob_id })).await;
    for _ in 0..100 {
        if destroyed["error"]["data"]["code"] != json!("mob_destroy_incomplete") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        destroyed = door(host, "meta/mobs/destroy", json!({ "mob_id": mob_id })).await;
    }
    destroyed
}

/// A write of the record the store does not answer. The request is refused
/// with "the outcome is not known", and the same request reads the record
/// once more, so the mob answers at once by what the record holds: nothing
/// where the write did not land, the row where it landed. So with a
/// withdrawal. Where that read fails too, whether the record holds the row
/// is not known and the mob says exactly that, neither "granted" nor "not
/// granted", until a request of the host reads the record. Nothing is
/// written back, and a succession that is refused asks for no write at all.
#[tokio::test]
async fn a_record_write_that_does_not_answer_is_followed_by_a_read_of_the_record() {
    let stored = RegisterHost::new("register-flaky");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "heir"]).await;
    let chair = party_now(&mob, "chair").await;
    let heir = party_now(&mob, "heir").await;
    let record = Arc::new(FlakyRecord::default());
    let declarations = host.work_register_declarations();
    declarations
        .keep_record_in_for_test(Box::new(Flaky(Arc::clone(&record))))
        .await;
    let request = budget_for("chair");
    let written = || {
        record
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };
    let outcome_not_known = |refused: &DeclarationRefusal| {
        matches!(
            refused,
            DeclarationRefusal::RecordOutcomeNotKnown { state, .. }
                if state.contains("read again in this request")
        )
    };

    // The record write of a declaration does not answer, and did not land.
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .declare_grant(&mob, &request)
        .await
        .expect_err("the record write did not answer");
    assert_eq!(refused.kind(), "record_outcome_not_known", "{refused}");
    assert!(outcome_not_known(&refused), "{refused}");
    assert_eq!(written(), None, "the write did not land");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "the request read the record again: it holds no grant, and the mob answers so"
    );

    // The record write of a declaration does not answer, and landed: the
    // grant is answered at once, and the same declaration again finds the
    // row in the record.
    record.lands.store(true, Ordering::SeqCst);
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .declare_grant(&mob, &request)
        .await
        .expect_err("the record write did not answer");
    assert!(outcome_not_known(&refused), "{refused}");
    record.lands.store(false, Ordering::SeqCst);
    assert!(written().is_some(), "the write landed");
    assert!(
        matches!(
            grant_answer(&mob, &chair, ITEM, &["budget"]).await,
            GrantAnswer::Granted(_)
        ),
        "the request read the record again: it holds the grant, and the mob answers it"
    );
    let (grant, outcome) = declarations
        .declare_grant(&mob, &request)
        .await
        .expect("the same declaration again");
    assert_eq!(
        outcome,
        DeclarationOutcome::Unchanged,
        "the write had landed: the same declaration changes nothing"
    );
    let reference = grant.reference();
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference.clone())
    );

    // The record write of a withdrawal does not answer, and did not land:
    // the grant is answered as the record still holds it.
    let before = written();
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .withdraw_grant(&mob, "budget")
        .await
        .expect_err("the record write did not answer");
    assert_eq!(refused.kind(), "record_outcome_not_known", "{refused}");
    assert!(outcome_not_known(&refused), "{refused}");
    assert_eq!(written(), before, "the withdrawal did not land");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference.clone()),
        "the record still holds the grant, and nothing took it out of the mob"
    );

    // The read after a write that did not answer fails too: not known,
    // until a request of the host reads the record.
    record.blind.store(true, Ordering::SeqCst);
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .withdraw_grant(&mob, "budget")
        .await
        .expect_err("the record write did not answer");
    assert!(outcome_not_known(&refused), "{refused}");
    record.blind.store(false, Ordering::SeqCst);
    assert_eq!(written(), before, "the withdrawal did not land");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "whether the record still holds the grant is not known, and the mob says so"
    );
    let view = declarations
        .read(&mob)
        .await
        .expect("a request of the host reads the record");
    assert_eq!(grants_of(&view), vec![("budget", Standing::InForce)]);
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );

    // The record write of a withdrawal does not answer, and landed.
    record.lands.store(true, Ordering::SeqCst);
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .withdraw_grant(&mob, "budget")
        .await
        .expect_err("the record write did not answer");
    assert!(outcome_not_known(&refused), "{refused}");
    record.lands.store(false, Ordering::SeqCst);
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted,
        "the request read the record again: the withdrawal had landed"
    );
    let withdrawn = declarations
        .withdraw_grant(&mob, "budget")
        .await
        .expect("the same withdrawal again");
    assert!(!withdrawn, "the record holds no such grant");

    // A succession that rests on the end of a seat that stands is refused
    // before any write: the record is asked for none and stays as it is.
    let standing = SuccessionRequest {
        work: "ended-item".to_string(),
        earlier: chair.clone(),
        later_member: "heir".to_string(),
        basis: StoredBasis::SeatEnded,
    };
    let before = written();
    record.fail.store(1, Ordering::SeqCst);
    let refused = declarations
        .record_succession(&mob, &standing)
        .await
        .expect_err("the chair's seat has not ended");
    assert_eq!(refused.kind(), "earlier_seat_not_ended", "{refused}");
    assert_eq!(
        record.fail.swap(0, Ordering::SeqCst),
        1,
        "a refused succession asks for no write"
    );
    assert_eq!(written(), before);
    assert_eq!(
        succession_answer(&mob, "ended-item", &chair, &heir).await,
        SuccessionAnswer::DoesNotSucceed
    );

    drop(declarations);
    drop(mob);
    end(host, records).await;
}

/// A read whose own entry cannot be made is refused, as a change is for
/// that cause: here a release the read asks first, of rows another
/// incarnation of the mob left in the record, whose write the store does
/// not answer. It is not shown as a record that cannot be read. The same
/// read again is served and shows the record without those rows.
#[tokio::test]
async fn a_read_whose_entry_fails_is_refused_and_not_shown_as_an_unreadable_record() {
    let stored = RegisterHost::new("register-read-refused");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let record = Arc::new(FlakyRecord::default());
    let declarations = host.work_register_declarations();
    declarations
        .keep_record_in_for_test(Box::new(Flaky(Arc::clone(&record))))
        .await;
    let (grant, _) = declarations
        .declare_grant(&mob, &budget_for("chair"))
        .await
        .expect("the grant is declared");
    let written = || {
        record
            .text
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("a stored record")
    };

    // A row of another incarnation of the mob is in the record.
    let other_incarnation = "1f0b7a52-0c2e-4b61-8a43-5d9e6c7b8a90";
    assert_ne!(grant.seat.mob_incarnation.to_string(), other_incarnation);
    let with_the_other_row = {
        let mut document: Value = serde_json::from_str(&written()).expect("the record is JSON");
        let mut other = document["grants"][0].clone();
        other["name"] = json!("left-behind");
        other["seat"]["mob_incarnation"] = json!(other_incarnation);
        document["grants"]
            .as_array_mut()
            .expect("the record holds a list of grants")
            .push(other);
        let revision = document["revision"].as_u64().expect("a revision");
        document["revision"] = json!(revision.saturating_add(1));
        document.to_string()
    };
    *record
        .text
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(with_the_other_row.clone());

    // The read asks the release of that row first, and the release's write
    // does not answer.
    record.fail.store(1, Ordering::SeqCst);
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert!(
        refused_as(&read, "record_outcome_not_known"),
        "the read is refused as a change is for that cause: {read}"
    );
    assert!(
        read.get("result").is_none(),
        "no answer says that the record could not be read: {read}"
    );
    assert_eq!(written(), with_the_other_row, "the release did not land");

    // The same read again.
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert!(served(&read), "{read}");
    assert_eq!(read["result"]["unreadable"], Value::Null, "{read}");
    assert_eq!(
        read["result"]["grants"].as_array().map(|grants| grants
            .iter()
            .map(|row| row["name"].clone())
            .collect::<Vec<_>>()),
        Some(vec![json!("budget")]),
        "{read}"
    );
    assert_eq!(rows_of(&written(), stored.launch_id.as_str()), 1);

    drop(declarations);
    drop(mob);
    end(host, records).await;
}

/// A request that is dropped while the store call of its write is under way
/// does not let go of the record: no other request reads the record before
/// that store call has ended, and the mob answers "not known" for the row
/// meanwhile. Once the store call ends, the request that waited reads a
/// record that holds the row.
#[tokio::test]
async fn a_request_dropped_inside_its_write_keeps_the_record_until_the_store_call_ends() {
    let stored = RegisterHost::new("register-dropped");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let record = Arc::new(FlakyRecord::default());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let under_way = Arc::new(AtomicUsize::new(0));
    let declarations = host.work_register_declarations();
    declarations
        .keep_record_in_for_test(Box::new(Gated {
            inner: Flaky(Arc::clone(&record)),
            gate: Arc::clone(&gate),
            under_way: Arc::clone(&under_way),
        }))
        .await;

    // The request is dropped inside its write.
    let dropped = {
        let declarations = Arc::clone(&declarations);
        let mob = mob.clone();
        tokio::spawn(async move {
            let request = budget_for("chair");
            declarations.declare_grant(&mob, &request).await
        })
    };
    for _ in 0..400 {
        if under_way.load(Ordering::SeqCst) == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        under_way.load(Ordering::SeqCst),
        1,
        "the store call of the request's write is under way"
    );
    dropped.abort();
    assert!(
        dropped.await.is_err_and(|ended| ended.is_cancelled()),
        "the request was dropped inside its write"
    );
    let reads_at_the_drop = record.reads.load(Ordering::SeqCst);
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "the row is open under the write"
    );

    // A second request waits: it reads nothing while that store call is
    // under way.
    let second = {
        let declarations = Arc::clone(&declarations);
        let mob = mob.clone();
        tokio::spawn(async move { declarations.read(&mob).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !second.is_finished(),
        "the second request waits for the store call of the dropped one"
    );
    assert_eq!(
        record.reads.load(Ordering::SeqCst),
        reads_at_the_drop,
        "no request read the record while that store call was under way"
    );

    // The store call ends: the write landed.
    gate.add_permits(1);
    let view = tokio::time::timeout(Duration::from_secs(10), second)
        .await
        .expect("the second request ends")
        .expect("the second request ran to its end")
        .expect("the second request is served");
    assert_eq!(
        grants_of(&view),
        vec![("budget", Standing::InForce)],
        "the request that waited reads a record that holds the row"
    );
    let reference = view
        .grants
        .first()
        .map(|(row, _)| row.reference())
        .expect("a grant");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );
    assert_eq!(
        under_way.load(Ordering::SeqCst),
        1,
        "one write was asked for"
    );

    drop(declarations);
    drop(mob);
    end(host, records).await;
}

/// Rows of an incarnation of a mob that has ended, still in the stored
/// record when a launch starts (a release whose write did not land before
/// the host stopped), leave the record with no request about them: the
/// launch asks their release where it first reads the record, at its start,
/// and where it could not read then what stands under their mob's id, at
/// its next request. The rows of a mob that stands stay.
#[tokio::test]
async fn a_launch_takes_the_rows_of_an_ended_incarnation_out_of_the_record() {
    let stored = RegisterHost::new("register-start");
    let (host, records) = stored.launch().await;
    let second = format!("register-rows-start-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    {
        let mob = resolved(&host, &second_id).await;
        seat(&mob, &["desk"]).await;
    }
    let declared = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({
            "mob_id": second,
            "name": "triage",
            "member": "desk",
            "work_id": ITEM,
            "scope": ["priority"],
        }),
    )
    .await;
    assert!(served(&declared), "{declared}");
    {
        let mob = host.mob_handle();
        seat(&mob, &["chair"]).await;
    }
    let kept = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({ "name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"] }),
    )
    .await;
    assert!(served(&kept), "{kept}");
    let with_the_ended_mobs_row = stored_record(&records)
        .await
        .expect("the record holds the rows");
    assert_eq!(rows_of(&with_the_ended_mobs_row, &second), 1);
    let destroyed = destroy_the_mob(&host, &second).await;
    assert!(served(&destroyed), "the host destroys the mob: {destroyed}");
    let after_the_destroy = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(rows_of(&after_the_destroy, &second), 0);
    end(host, records).await;

    // The host stopped with the ended mob's row in its record.
    let records = SqliteMetadataStore::open(&stored.records).expect("the host's records");
    let left = with_rows_put_back(&after_the_destroy, &with_the_ended_mobs_row, &second);
    assert_eq!(rows_of(&left, &second), 1);
    records
        .set_realm_document(DECLARED_DOCUMENT, Some(&left))
        .await
        .expect("the record is replaced");
    drop(records);

    // The next launch, and one request about another mob.
    let (host, records) = stored.launch().await;
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(
        read["result"]["grants"][0]["standing"],
        json!("in_force"),
        "the launch mob's own grant stands: {read}"
    );
    let now = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(
        rows_of(&now, &second),
        0,
        "no mob stands under the id: the row of its ended incarnation left the record: {now}"
    );
    assert_eq!(
        rows_of(&now, stored.launch_id.as_str()),
        1,
        "the launch mob's row stays: {now}"
    );
    end(host, records).await;
}

/// A release that could not read what stands under a mob's id is owed: the
/// rows stay in the record and are in no load's image, so the mob answers
/// "not known" for them. A request that names the mob reads from the loaded
/// mob that the rows' incarnation stands and settles the owed release
/// before its own input: the same declaration again changes nothing, is
/// not refused, and the grant is answered at once.
#[tokio::test]
async fn a_request_that_names_a_mob_settles_the_owed_release_of_its_rows_first() {
    let stored = RegisterHost::new("register-owed");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let budget = json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert!(served(&declared), "{declared}");
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference.clone())
    );
    let before = stored_record(&records).await;

    // The host's records cannot say what stands under the mob's id, and a
    // release of the mob's rows is asked.
    let said = Arc::new(SaidStandings::default());
    let standings: Arc<dyn HostedMobStandings> = said.clone();
    let declarations = host.work_register_declarations();
    declarations
        .read_standings_through_for_test(Arc::downgrade(&standings))
        .await;
    let incarnation = mob.work_register_host_facts().incarnation();
    let released = declarations
        .release_rows_of_ended_mob(stored.launch_id.as_str(), Some(incarnation))
        .await
        .expect("the release answers");
    assert_eq!(released, ReleasedRows::Owed);
    assert_eq!(
        stored_record(&records).await,
        before,
        "an owed release writes nothing"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "a row whose release is owed is in no load's image"
    );

    // The same declaration again.
    let again = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget).await;
    assert_eq!(again["result"]["outcome"], json!("unchanged"), "{again}");
    assert_eq!(
        again["result"]["grant"]["reference"],
        json!(reference),
        "{again}"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );
    assert_eq!(stored_record(&records).await, before);

    drop(declarations);
    drop(standings);
    drop(said);
    drop(mob);
    end(host, records).await;
}

/// A mob created under an id whose earlier incarnation's release is still
/// owed takes the place at its load. The destroy's release could not read
/// what stands under the id, so the earlier mob's row stays in the record
/// and the record still holds the writer of that mob's load. The load of
/// the mob created under the id then gives its writer, which takes the
/// place; the owed release is asked at that load, which proves that
/// another incarnation stands; and the load is brought to its image. All
/// of it with no request on the register's door.
#[tokio::test]
async fn a_mob_created_under_an_id_whose_release_is_owed_takes_the_place_at_its_load() {
    let stored = RegisterHost::new("register-owed-create");
    let (host, records) = stored.launch().await;
    let second = format!("register-rows-owed-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    {
        let mob = resolved(&host, &second_id).await;
        seat(&mob, &["desk"]).await;
    }
    let declare = json!({
        "mob_id": second,
        "name": "triage",
        "member": "desk",
        "work_id": ITEM,
        "scope": ["priority"],
    });
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, declare.clone()).await;
    assert!(served(&declared), "{declared}");

    // The host's records cannot say what stands under an id, and the host
    // destroys the mob: the release of its row is owed.
    let said = Arc::new(SaidStandings::default());
    let standings: Arc<dyn HostedMobStandings> = said.clone();
    host.work_register_declarations()
        .read_standings_through_for_test(Arc::downgrade(&standings))
        .await;
    let destroyed = destroy_the_mob(&host, &second).await;
    assert!(served(&destroyed), "the host destroys the mob: {destroyed}");
    let after_the_destroy = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(
        rows_of(&after_the_destroy, &second),
        1,
        "the release is owed: the row stays in the record: {after_the_destroy}"
    );

    // A mob is created under the id. Its load takes the place and asks the
    // owed release, with no request on the register's door.
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": hosted_config(&second) }),
    )
    .await;
    assert!(served(&made), "a mob is created under the id: {made}");
    let mob = resolved(&host, &second_id).await;
    let after_the_load = stored_record(&records)
        .await
        .expect("the record is still there");
    assert_eq!(
        rows_of(&after_the_load, &second),
        0,
        "the owed release was asked at the new mob's load: {after_the_load}"
    );
    seat(&mob, &["desk"]).await;
    let desk = party_now(&mob, "desk").await;
    assert_eq!(
        grant_answer(&mob, &desk, ITEM, &["priority"]).await,
        GrantAnswer::NotGranted,
        "the load holds its image: no grant, which is not \"not known\""
    );

    // The register's door serves the new mob.
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, declare).await;
    assert_eq!(
        declared["result"]["outcome"],
        json!("applied"),
        "{declared}"
    );
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    assert_eq!(
        grant_answer(&mob, &desk, ITEM, &["priority"]).await,
        GrantAnswer::Granted(reference)
    );

    drop(mob);
    shut_down(&host, &[&second_id]).await;
    drop(host);
    drop(records);
    drop(standings);
    drop(said);
}

/// A handle of another incarnation of a mob than the one whose load the
/// host's record writes names no load of that record. A declaration through
/// it is refused `not_the_host`. A read through it is served and asks that
/// handle nothing: each row reads "not known", as not declared in this
/// load. No row of the mob that stands leaves the record, and that mob
/// answers its grant as before.
#[tokio::test]
async fn a_handle_of_another_incarnation_names_no_load_the_record_writes() {
    let id = format!("register-rows-two-lives-{}", uuid::Uuid::new_v4().simple());
    let definition =
        || MobDefinition::from_toml(&hosted_config(&id)).expect("a definition with one profile");

    // An earlier mob under the id, in a state directory of its own. Its
    // launch ends; its handle is kept.
    let earlier = RegisterHost::of(definition());
    let (earlier_host, earlier_records) = earlier.launch().await;
    let old = earlier_host.mob_handle();
    end(earlier_host, earlier_records).await;

    // The mob that stands under the id, in another state directory.
    let stored = RegisterHost::of(definition());
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    assert_eq!(old.mob_id(), mob.mob_id());
    assert_ne!(
        old.work_register_host_facts().incarnation(),
        mob.work_register_host_facts().incarnation(),
        "two incarnations under one id"
    );
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let declared = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]}),
    )
    .await;
    assert!(served(&declared), "{declared}");
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    let before = stored_record(&records).await;
    let declarations = host.work_register_declarations();

    // A declaration and a read through the other incarnation's handle.
    let refused = declarations
        .declare_grant(&old, &budget_for("chair"))
        .await
        .expect_err("the handle names no load this record writes");
    assert_eq!(refused.kind(), "not_the_host", "{refused}");
    let view = declarations.read(&old).await.expect("the read is served");
    assert_eq!(
        grants_of(&view),
        vec![("budget", Standing::NotKnown("not_declared_in_this_load"))],
        "the read asks the other incarnation's handle nothing"
    );
    assert_eq!(
        stored_record(&records).await,
        before,
        "no row of the mob that stands left the record"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );

    drop(declarations);
    drop(old);
    drop(mob);
    end(host, records).await;
}

/// A load the host's record let go of has no host to answer from. Where a
/// release reads that no mob stands under a mob's id, the record lets go of
/// the load's writer and of its door with it: every question of a declared
/// row is then "not known" in that load, a use among them, and the load
/// gives no second writer, so a request through it is refused.
#[tokio::test]
async fn a_load_the_record_let_go_of_answers_not_known_and_gives_no_second_writer() {
    let stored = RegisterHost::new("register-let-go");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "heir"]).await;
    let chair = party_now(&mob, "chair").await;
    let heir = party_now(&mob, "heir").await;
    let budget = json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]});
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert!(served(&declared), "{declared}");
    let recorded = door(
        &host,
        REGISTER_SUCCESSION_RECORD_METHOD,
        json!({
            "work_id": ITEM,
            "earlier": party_json(&chair),
            "later_member": "heir",
            "basis": "work_moved",
        }),
    )
    .await;
    assert!(served(&recorded), "{recorded}");
    let generation = recorded["result"]["succession"]["generation"]
        .as_u64()
        .expect("a generation");
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Succeeds
    );

    // The host's records say that no mob stands under the id, and a
    // release of the mob's rows is asked.
    let said = Arc::new(SaidStandings::default());
    said.say(stored.launch_id.as_str(), WorkDeclaredMobStanding::NoMob);
    let standings: Arc<dyn HostedMobStandings> = said.clone();
    let declarations = host.work_register_declarations();
    declarations
        .read_standings_through_for_test(Arc::downgrade(&standings))
        .await;
    let facts = mob.work_register_host_facts();
    let released = declarations
        .release_rows_of_ended_mob(stored.launch_id.as_str(), Some(facts.incarnation()))
        .await
        .expect("the release answers");
    assert_eq!(released, ReleasedRows::TakenOut(2));

    // The load has no host to answer from.
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::NotKnown
    );
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown,
        "a load whose door the host no longer keeps is asked nothing"
    );
    let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget).await;
    assert!(
        refused_as(&refused, "not_the_host"),
        "a load gives no second writer: {refused}"
    );

    drop(facts);
    drop(declarations);
    drop(standings);
    drop(said);
    drop(mob);
    end(host, records).await;
}

/// A take-over uses the succession it stands on through the host's record:
/// the mob asks its host by the door the host gave the load, the record
/// writes the row as used, and the load names it as used by the time the
/// use is answered. A generation the row does not have and a second use are
/// refused and write nothing. The used row stays on record across a
/// restart, where no new take-over is made on it, and the same succession recorded
/// again makes a new row.
#[tokio::test]
async fn a_use_of_a_succession_is_written_by_the_hosts_record_and_read_as_used() {
    let stored = RegisterHost::new("register-use");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "heir"]).await;
    let chair = party_now(&mob, "chair").await;
    let heir = party_now(&mob, "heir").await;
    let record_it = json!({
        "work_id": ITEM,
        "earlier": party_json(&chair),
        "later_member": "heir",
        "basis": "work_moved",
    });
    let recorded = door(&host, REGISTER_SUCCESSION_RECORD_METHOD, record_it.clone()).await;
    assert!(served(&recorded), "{recorded}");
    let generation = recorded["result"]["succession"]["generation"]
        .as_u64()
        .expect("a generation");
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Succeeds
    );
    let facts = mob.work_register_host_facts();

    // A generation the row does not have.
    let before = stored_record(&records).await;
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation.saturating_add(1))
            .await,
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::NoSuchRow)
    );
    assert_eq!(stored_record(&records).await, before);

    // The use.
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::Written
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Used,
        "the load names the row as used once the use is answered"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(
        (
            &read["result"]["successions"][0]["standing"],
            &read["result"]["successions"][0]["reason"],
            &read["result"]["successions"][0]["used"],
        ),
        (&json!("not_in_force"), &json!("used"), &json!(true)),
        "{read}"
    );
    let with_the_use = stored_record(&records).await;
    assert_ne!(with_the_use, before, "the record holds the use");

    // A second use.
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::Refused(WorkSuccessionUseRefusal::AlreadyUsed)
    );
    assert_eq!(stored_record(&records).await, with_the_use);
    drop(facts);
    drop(mob);
    end(host, records).await;

    // After a restart the row is used still, and the start wrote nothing.
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Used
    );
    assert_eq!(stored_record(&records).await, with_the_use);

    // The same succession recorded again makes a new row.
    let again = door(&host, REGISTER_SUCCESSION_RECORD_METHOD, record_it).await;
    assert_eq!(again["result"]["outcome"], json!("applied"), "{again}");
    assert_ne!(
        again["result"]["succession"]["generation"].as_u64(),
        Some(generation),
        "a new generation: {again}"
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Succeeds
    );
    drop(mob);
    end(host, records).await;
}

/// A use whose write the store does not answer is "not known", and nothing
/// is taken over on it. The same call reads the record once more, so the
/// load answers at once by what the record holds: the row in force where
/// the write did not land, and the same use asked again is written; the row
/// as used where it landed.
#[tokio::test]
async fn a_use_whose_write_does_not_answer_is_not_known_and_the_record_is_read_again() {
    let stored = RegisterHost::new("register-use-flaky");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "heir"]).await;
    let chair = party_now(&mob, "chair").await;
    let heir = party_now(&mob, "heir").await;
    let record = Arc::new(FlakyRecord::default());
    let declarations = host.work_register_declarations();
    declarations
        .keep_record_in_for_test(Box::new(Flaky(Arc::clone(&record))))
        .await;
    let request = SuccessionRequest {
        work: ITEM.to_string(),
        earlier: chair.clone(),
        later_member: "heir".to_string(),
        basis: StoredBasis::WorkMoved,
    };
    let (succession, _) = declarations
        .record_succession(&mob, &request)
        .await
        .expect("the succession is recorded");
    let generation = succession.generation;
    let facts = mob.work_register_host_facts();

    // The write of the use does not answer, and did not land: the row is
    // in force again at once, and the same use is made and written.
    record.fail.store(1, Ordering::SeqCst);
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Succeeds,
        "the call read the record again: the row is not used"
    );
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::Written
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Used
    );

    // The succession is recorded again, and the write of its use does not
    // answer but lands: not known for the call, and the row reads used at
    // once.
    let (succession, outcome) = declarations
        .record_succession(&mob, &request)
        .await
        .expect("the succession is recorded again");
    assert_eq!(outcome, DeclarationOutcome::Applied);
    let generation = succession.generation;
    record.lands.store(true, Ordering::SeqCst);
    record.fail.store(1, Ordering::SeqCst);
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown,
        "the call's answer stays what the unknown end gave"
    );
    record.lands.store(false, Ordering::SeqCst);
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Used,
        "the call read the record again: the write had landed"
    );

    drop(facts);
    drop(declarations);
    drop(mob);
    end(host, records).await;
}

/// Where the read after a use's unanswered write fails too, the row stays
/// "not known": the load holds no reading of it and does not ask its host
/// again. A request of the host that reads the record ends it: the row is
/// in force, and the same use is made and written.
#[tokio::test]
async fn a_use_stays_not_known_where_the_record_cannot_be_read_after_its_write_either() {
    let stored = RegisterHost::new("register-use-blind");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair", "heir"]).await;
    let chair = party_now(&mob, "chair").await;
    let heir = party_now(&mob, "heir").await;
    let record = Arc::new(FlakyRecord::default());
    let declarations = host.work_register_declarations();
    declarations
        .keep_record_in_for_test(Box::new(Flaky(Arc::clone(&record))))
        .await;
    let request = SuccessionRequest {
        work: ITEM.to_string(),
        earlier: chair.clone(),
        later_member: "heir".to_string(),
        basis: StoredBasis::WorkMoved,
    };
    let (succession, _) = declarations
        .record_succession(&mob, &request)
        .await
        .expect("the succession is recorded");
    let generation = succession.generation;
    let facts = mob.work_register_host_facts();

    record.blind.store(true, Ordering::SeqCst);
    record.fail.store(1, Ordering::SeqCst);
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown
    );
    record.blind.store(false, Ordering::SeqCst);
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::NotKnown,
        "the record could not be read after the write either: the row is not known"
    );
    let reads = record.reads.load(Ordering::SeqCst);
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::NotKnown
    );
    assert_eq!(
        record.reads.load(Ordering::SeqCst),
        reads,
        "the load does not ask its host while it holds no reading of the row"
    );

    // A request of the host reads the record.
    let view = declarations
        .read(&mob)
        .await
        .expect("a request of the host reads the record");
    assert_eq!(view.successions.len(), 1, "{view:?}");
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Succeeds
    );
    assert_eq!(
        facts
            .use_succession(&work(ITEM), &chair, &heir, generation)
            .await,
        WorkSuccessionUseAnswer::Written
    );
    assert_eq!(
        succession_answer(&mob, ITEM, &chair, &heir).await,
        SuccessionAnswer::Used
    );

    drop(facts);
    drop(declarations);
    drop(mob);
    end(host, records).await;
}

/// Whether `handle` is answered the read of whether its mob's composition
/// speaks, within a bounded number of looks: the mob answers by the state
/// its actor last published.
async fn read_answers(handle: &MobHandle, answered: bool) -> bool {
    for _ in 0..200 {
        if crate::mob_handle_runtime::composition_authority_read_through(handle).is_ok() == answered
        {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    false
}

/// The record keeps the handle of the launch's mob and reads through it, in
/// each call, whether the launch speaks; it keeps no reading. Over a handle
/// the mob refuses the read to, the reading was not made, which is not "the
/// launch does not speak": a change is refused as `launch_not_read` and
/// writes nothing, the view does not say whether the launch declares, and
/// the load holds no image, so the mob answers "not known". From the moment
/// the mob answers that same handle, the same record writes, and the mob
/// answers the row: nothing of the refused reading stayed. When the mob
/// refuses the handle again, the record refuses again and the row reads
/// "not known": nothing of the answered reading stayed either. And once the
/// mob answers again, the row is in force again with no request about it.
#[tokio::test]
async fn the_record_reads_through_the_handle_whether_the_launch_speaks_at_each_use() {
    let stored = RegisterHost::new("register-read-through");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;

    // A handle of the launch's mob for a principal the mob granted
    // nothing: the mob refuses it every read of its state.
    let principal = meerkat_core::auth::PrincipalId::new("register-read-through-reader")
        .expect("a principal id");
    let reader = mob
        .clone()
        .with_command_authority(CommandAuthority::principal(MobControlPrincipal::External(
            principal.clone(),
        )));
    assert!(
        crate::mob_handle_runtime::composition_authority_read_through(&mob)
            .expect("the launch's own handle is answered")
            .speaks_for_composition(),
        "the launch speaks"
    );
    assert!(
        crate::mob_handle_runtime::composition_authority_read_through(&reader).is_err(),
        "the mob refuses the read to a principal it granted nothing"
    );
    let declarations = host.work_register_declarations();
    declarations
        .read_the_launch_through_for_test(reader.clone())
        .await;
    let budget = json!({"name": "budget", "member": "chair", "work_id": ITEM, "scope": ["budget"]});

    // The read is refused: the reading was not made.
    let before = stored_record(&records).await;
    let refused = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget.clone()).await;
    assert!(refused_as(&refused, "launch_not_read"), "{refused}");
    assert_eq!(stored_record(&records).await, before, "nothing is written");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "a reading that was not made gives the load no image"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert!(served(&read), "{read}");
    assert!(
        read["result"].get("declares").is_none(),
        "the view does not say whether the launch declares: {read}"
    );

    // The mob grants the principal the read. The same record, over the
    // same handle, now writes, and the mob answers the row.
    mob.grant_scopes(
        MobControlPrincipal::Owner,
        principal.clone(),
        std::collections::BTreeSet::from([ControlScope::List]),
        None,
    )
    .await
    .expect("the mob records the grant of the read");
    assert!(
        read_answers(&reader, true).await,
        "the mob answers the read to the principal it granted it"
    );
    let declared = door(&host, REGISTER_GRANT_DECLARE_METHOD, budget).await;
    assert_eq!(
        declared["result"]["outcome"],
        json!("applied"),
        "an answered read that speaks lets the record write: {declared}"
    );
    let reference = declared["result"]["grant"]["reference"]
        .as_str()
        .expect("a reference")
        .to_string();
    let with_the_grant = stored_record(&records).await;
    assert_ne!(with_the_grant, before, "the record holds the grant");
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference.clone())
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["declares"], json!(true), "{read}");
    assert_eq!(
        read["result"]["grants"][0]["standing"],
        json!("in_force"),
        "{read}"
    );

    // The mob takes the read back: the record refuses again, and the row
    // it holds reads "not known".
    mob.revoke_scopes(MobControlPrincipal::Owner, principal.clone(), None)
        .await
        .expect("the mob takes the grant of the read back");
    assert!(
        read_answers(&reader, false).await,
        "the mob refuses the read again"
    );
    let refused = door(
        &host,
        REGISTER_GRANT_WITHDRAW_METHOD,
        json!({"name": "budget"}),
    )
    .await;
    assert!(refused_as(&refused, "launch_not_read"), "{refused}");
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert!(
        read["result"].get("declares").is_none(),
        "the view does not say whether the launch declares: {read}"
    );
    assert_eq!(
        (
            &read["result"]["grants"][0]["standing"],
            &read["result"]["grants"][0]["reason"]
        ),
        (&json!("not_known"), &json!("not_declared_in_this_load")),
        "{read}"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotKnown,
        "the load holds no image while the reading is not made"
    );
    assert_eq!(
        stored_record(&records).await,
        with_the_grant,
        "the refused withdrawal wrote nothing"
    );

    // The mob answers the handle again: the row is in force again.
    mob.grant_scopes(
        MobControlPrincipal::Owner,
        principal,
        std::collections::BTreeSet::from([ControlScope::List]),
        None,
    )
    .await
    .expect("the mob records the grant of the read");
    assert!(
        read_answers(&reader, true).await,
        "the mob answers the read again"
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["declares"], json!(true), "{read}");
    assert_eq!(
        read["result"]["grants"][0]["standing"],
        json!("in_force"),
        "{read}"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::Granted(reference)
    );

    drop(declarations);
    drop(reader);
    drop(mob);
    end(host, records).await;
}

/// The reference application of `runtime`, as an open console.
fn open_console(runtime: &UnifiedRuntime) -> axum::Router {
    runtime.build_reference_app_router(crate::runtime::RuntimeDecisionState::local_console(
        crate::ConsolePolicy {
            require_app_auth: false,
            ..Default::default()
        },
        None,
    ))
}

/// One request on the console RPC, with its answer.
async fn console(app: &axum::Router, method: &str, params: Value) -> Value {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(
            json!({"jsonrpc": "2.0", "id": "row", "method": method, "params": params}).to_string(),
        ))
        .expect("console request");
    let response = tokio::time::timeout(Duration::from_secs(10), app.clone().oneshot(request))
        .await
        .expect("the console answers in time")
        .expect("the console answers");
    let body = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("the console's answer");
    serde_json::from_slice(&body).expect("an answer in JSON")
}

/// The host's declarations are the host door's: on an open console, where
/// nothing else stands between a request and a method, each of the four
/// writes is no method at all, and nothing is declared.
#[tokio::test]
async fn no_console_request_declares_a_host_fact_of_the_register() {
    let stored = RegisterHost::new("register-console");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let app = open_console(&host);
    let params = json!({
        "name": "budget",
        "member": "chair",
        "work_id": ITEM,
        "scope": ["budget"],
        "earlier": party_json(&chair),
        "later_member": "chair",
        "basis": "work_moved",
    });
    for method in WORK_REGISTER_HOST_MUTATE_METHODS {
        let answer = console(&app, method, params.clone()).await;
        assert_eq!(
            answer["error"]["code"],
            json!(-32601),
            "{method} is no method of the console: {answer}"
        );
    }
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted
    );
    let read = door(&host, REGISTER_DECLARED_GET_METHOD, json!({})).await;
    assert_eq!(read["result"]["grants"], json!([]), "{read}");
    assert_eq!(read["result"]["successions"], json!([]), "{read}");
    drop(mob);
    end(host, records).await;
}

/// The register is kept in a mob's WorkGraph. On a host whose mobs have
/// none, each of the five methods answers what the WorkGraph's own methods
/// answer there, and nothing is declared or recorded.
#[tokio::test]
async fn a_host_without_a_workgraph_answers_the_register_doors_as_the_workgraph_doors() {
    let stored = RegisterHost::new("register-no-workgraph");
    let (host, records) = stored.launch_without_workgraph().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let not_configured = door(&host, "meta/workgraph/snapshot", json!({})).await;
    assert!(
        not_configured["error"]["data"]["kind"] == json!("workgraph_unavailable"),
        "a host without a WorkGraph says so on a WorkGraph method: {not_configured}"
    );
    let params = json!({
        "name": "budget",
        "member": "chair",
        "work_id": ITEM,
        "scope": ["budget"],
        "earlier": party_json(&chair),
        "later_member": "chair",
        "basis": "work_moved",
    });
    for method in WORK_REGISTER_HOST_READ_METHODS
        .iter()
        .chain(WORK_REGISTER_HOST_MUTATE_METHODS)
    {
        let answer = door(&host, method, params.clone()).await;
        assert_eq!(
            answer["error"], not_configured["error"],
            "{method} answers as a WorkGraph method does: {answer}"
        );
    }
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted
    );
    assert_eq!(stored_record(&records).await, None, "nothing is recorded");
    drop(mob);
    end(host, records).await;
}

/// A request that names a mob this host does not hold is answered as any
/// request to such a mob is: not found. It loads no mob, declares nothing
/// and writes nothing.
#[tokio::test]
async fn a_register_request_for_a_mob_the_host_does_not_hold_is_not_found_and_loads_nothing() {
    let stored = RegisterHost::new("register-not-held");
    let (host, records) = stored.launch().await;
    let mob = host.mob_handle();
    seat(&mob, &["chair"]).await;
    let chair = party_now(&mob, "chair").await;
    let stranger = format!("register-rows-stranger-{}", uuid::Uuid::new_v4().simple());
    let not_found = door(
        &host,
        "meta/workgraph/snapshot",
        json!({ "mob_id": stranger }),
    )
    .await;
    assert!(
        not_found.get("error").is_some(),
        "a request for a mob the host does not hold is refused: {not_found}"
    );
    let before = known(&host).await;
    let params = json!({
        "mob_id": stranger,
        "name": "budget",
        "member": "chair",
        "work_id": ITEM,
        "scope": ["budget"],
        "earlier": party_json(&chair),
        "later_member": "chair",
        "basis": "work_moved",
    });
    for method in WORK_REGISTER_HOST_READ_METHODS
        .iter()
        .chain(WORK_REGISTER_HOST_MUTATE_METHODS)
    {
        let answer = door(&host, method, params.clone()).await;
        assert_eq!(
            answer["error"], not_found["error"],
            "{method} answers the ordinary not-found: {answer}"
        );
    }
    let after = known(&host).await;
    assert_eq!(
        (&after.loaded, &after.not_loaded),
        (&before.loaded, &before.not_loaded),
        "no mob was loaded or made known"
    );
    assert_eq!(
        grant_answer(&mob, &chair, ITEM, &["budget"]).await,
        GrantAnswer::NotGranted
    );
    assert_eq!(stored_record(&records).await, None, "nothing is recorded");
    drop(mob);
    end(host, records).await;
}

// ---------------------------------------------------------------------------
// The register's tools on a member's surface, where the launch asked for
// them (`MobBootstrapSpec::with_member_work_register_tools`): what the host
// declared on its door reaches a member's ruling through the member's own
// tool, called by the member's model in a turn of the member.
// ---------------------------------------------------------------------------

/// The config of a mob whose workers have the WorkGraph tools.
fn workers_with_workgraph_tools(mob_id: &str) -> String {
    format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n[profiles.worker.tools]\ncomms = true\nworkgraph = true\n\n[profiles.worker.tools.discovery]\nmode = \"deferred\"\n"
    )
}

/// The message that has [`ToolCaller`] make the call queued under `call`.
fn make_the_call(call: &str) -> String {
    format!("make the register call {call}")
}

/// A call a member's model made: what the request that made it offered the
/// model, and the tool's answer as the session's next request carried it.
#[derive(Debug, Clone)]
struct MadeCall {
    id: String,
    /// The names of the tools the model was offered when it made the call.
    offered: Vec<String>,
    /// The tool result the model was shown for the call: whether it is an
    /// error, and its text.
    answer: Option<(bool, String)>,
}

impl MadeCall {
    /// The tool's answer to the call, as the model was shown it: whether
    /// it is an error, and its JSON.
    fn answered(&self) -> (bool, Value) {
        let Some((is_error, text)) = self.answer.as_ref() else {
            panic!("the call {} was made and never answered", self.id);
        };
        (
            *is_error,
            serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.clone())),
        )
    }

    /// The code of the register's refusal the call was answered with, as
    /// the tool error's typed data carries it; `None` where the call was
    /// answered and not refused.
    fn refusal(&self) -> Option<String> {
        let (is_error, answer) = self.answered();
        if !is_error {
            return None;
        }
        Some(
            answer["data"]["refusal"]["code"]
                .as_str()
                .unwrap_or_else(|| panic!("an error that is no register refusal: {answer}"))
                .to_string(),
        )
    }

    /// The register's tools among the tools the model was offered, sorted.
    fn register_tools(&self) -> Vec<&str> {
        let mut offered: Vec<&str> = self
            .offered
            .iter()
            .map(String::as_str)
            .filter(|name| name.starts_with("workgraph_register_"))
            .collect();
        offered.sort_unstable();
        offered
    }
}

/// A model that makes the one tool call a row queued under an id, in a
/// session that was sent [`make_the_call`] of that id. It keeps the tools
/// the request offered it, and the tool result the session's next request
/// carries for the call, read from that request's tool results. It answers
/// every other request with text.
#[derive(Default)]
struct ToolCaller {
    /// The call a row queued: its id, the tool and the arguments.
    queued: std::sync::Mutex<Option<(String, String, Value)>>,
    /// The calls made.
    made: std::sync::Mutex<Vec<MadeCall>>,
}

impl ToolCaller {
    /// Queue the call of `tool` with `args` under the id `call`.
    fn queue(&self, call: &str, tool: &str, args: Value) {
        *self
            .queued
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((call.to_string(), tool.to_string(), args));
    }

    /// The call `call`, once the model made it.
    fn made(&self, call: &str) -> Option<MadeCall> {
        self.made
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|made| made.id == call)
            .cloned()
    }
}

#[async_trait]
impl LlmClient for ToolCaller {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let mut made = self
            .made
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A request that carries a tool result for an earlier call shows
        // the model that call's answer.
        for call in made.iter_mut().filter(|call| call.answer.is_none()) {
            call.answer = request.messages.iter().find_map(|message| match message {
                Message::ToolResults { results, .. } => results
                    .iter()
                    .find(|result| result.tool_use_id == call.id)
                    .map(|result| (result.is_error, result.text_content())),
                _ => None,
            });
        }
        let call = {
            let sent = format!("{:?}", request.messages);
            let mut queued = self
                .queued
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let asked = queued
                .as_ref()
                .is_some_and(|(id, _, _)| sent.contains(&make_the_call(id)));
            // An unoffered register tool must first be loaded through the
            // real catalog. Try once per call. An absent tool remains
            // unavailable even if the model attempts it after the refusal.
            if let Some((id, name, _)) = queued.as_ref().filter(|_| asked) {
                let load = format!("load-{id}");
                let offered = |name: &str| request.tools.iter().any(|tool| tool.name == name);
                if !offered(name)
                    && offered("tool_catalog_load")
                    && !made.iter().any(|call| call.id == load)
                {
                    Some((
                        load,
                        "tool_catalog_load".to_owned(),
                        json!({"names": [name]}),
                    ))
                } else {
                    queued.take()
                }
            } else {
                None
            }
        };
        let (liaison, stop_reason) = match call {
            Some((id, name, args)) => {
                made.push(MadeCall {
                    id: id.clone(),
                    offered: request
                        .tools
                        .iter()
                        .map(|tool| tool.name.to_string())
                        .collect(),
                    answer: None,
                });
                (
                    LlmEvent::ToolCallComplete {
                        id,
                        name,
                        args,
                        meta: None,
                    },
                    StopReason::ToolUse,
                )
            }
            None => (
                LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                },
                StopReason::EndTurn,
            ),
        };
        drop(made);
        let events = vec![
            Ok(liaison),
            Ok(crate::mob_handle_runtime::test_llm_usage::usage_event(
                request,
                Provider::OpenAI,
            )),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(stop_reason),
            }),
        ];
        Box::pin(futures::stream::iter(events))
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// Have the member `member` of `mob`'s mob call `tool` with `args` in a
/// turn of its own, under the call id `call`. The call as its model made
/// it: what the model was offered, and the answer it was shown, where it
/// was shown one.
async fn member_calls(
    mob: &MobHandle,
    model: &ToolCaller,
    member: &str,
    call: &str,
    tool: &str,
    args: Value,
) -> MadeCall {
    model.queue(call, tool, args);
    let handle = mob
        .member(&AgentIdentity::from(member))
        .await
        .unwrap_or_else(|error| panic!("the handle of the member {member}: {error}"));
    let turn = tokio::time::timeout(
        Duration::from_mins(1),
        handle.internal_turn(make_the_call(call)),
    )
    .await
    .map(|turn| turn.map(|_| "delivered").map_err(|error| error.to_string()));
    // The call's answer comes with the next request of the member's
    // session, in the same turn.
    for _ in 0..100 {
        if model.made(call).is_some_and(|made| made.answer.is_some()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    model.made(call).unwrap_or_else(|| {
        panic!("the model of {member} never made the call {call}; its turn: {turn:?}")
    })
}

/// The owner key of the member `name` of `mob`'s mob.
fn key_of(mob: &MobHandle, name: &str) -> WorkOwnerKey {
    meerkat_mob::lower_agent_identity_owner_key(mob.mob_id(), &AgentIdentity::from(name))
        .expect("a member's owner key")
}

/// The member `name` of `mob`'s mob, as a tool call designates it.
fn designated(mob: &MobHandle, name: &str) -> Value {
    json!({ "kind": "local", "key": key_of(mob, name) })
}

fn scope_of(topics: &[&str]) -> WorkDecisionScope {
    WorkDecisionScope::new(
        topics
            .iter()
            .map(|topic| WorkDecisionTopic::new(*topic).expect("a topic")),
    )
    .expect("a scope")
}

/// A work item of `graph`'s scope that the owner `owner` holds.
async fn held_item(graph: &WorkGraphService, owner: &WorkOwnerKey, title: &str) -> WorkItemId {
    let open = graph
        .create(meerkat::CreateWorkItemRequest {
            title: title.to_string(),
            ..meerkat::CreateWorkItemRequest::default()
        })
        .await
        .expect("the item is created");
    graph
        .claim(meerkat::ClaimWorkItemRequest {
            id: open.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: open.revision,
            owner: meerkat::WorkOwner::new(owner.clone()),
            lease_seconds: None,
            lease_expires_at: None,
        })
        .await
        .expect("the item is claimed for its owner")
        .id
}

/// What the register holds about one work item of a mob, read from the
/// register's store in the mob's scope.
struct RegisterOf<'a> {
    store: Arc<dyn WorkRegisterStore>,
    graph: &'a WorkGraphService,
    work: &'a WorkItemId,
}

impl RegisterOf<'_> {
    /// The responsibility that stands for the work, where one does.
    async fn responsibility(&self) -> Option<WorkResponsibility> {
        self.store
            .responsibility_for_work(
                self.graph.default_realm_id(),
                self.graph.default_namespace(),
                self.work,
            )
            .await
            .expect("the register's store is read")
    }

    /// The responsibility that stands for the work.
    async fn standing(&self) -> WorkResponsibility {
        self.responsibility()
            .await
            .expect("a responsibility stands for the work")
    }

    /// The proposals made on the work's responsibility, oldest first.
    async fn proposals(&self) -> Vec<WorkProposal> {
        let responsibility = self.standing().await;
        self.store
            .proposals_of(
                self.graph.default_realm_id(),
                self.graph.default_namespace(),
                &responsibility.id,
            )
            .await
            .expect("the register's store is read")
    }

    /// The rulings made on the work's responsibility, oldest first.
    async fn rulings(&self) -> Vec<WorkRuling> {
        let responsibility = self.standing().await;
        self.store
            .rulings_of(
                self.graph.default_realm_id(),
                self.graph.default_namespace(),
                &responsibility.id,
            )
            .await
            .expect("the register's store is read")
    }

    /// The arguments of a call that binds the member `decider` of `mob`'s
    /// mob as the decider of `topic`, on the version that stands.
    async fn bind(&self, mob: &MobHandle, decider: &str, topic: &str, key: &str) -> Value {
        let responsibility = self.standing().await;
        json!({
            "responsibility_id": responsibility.id,
            "expected_version": responsibility.version,
            "decider": designated(mob, decider),
            "scope": scope_of(&[topic]),
            "input_key": key,
        })
    }

    /// The arguments of a call that proposes `question` about `topic`, on
    /// the version that stands.
    async fn propose(&self, topic: &str, question: &str, key: &str) -> Value {
        let responsibility = self.standing().await;
        json!({
            "responsibility_id": responsibility.id,
            "expected_version": responsibility.version,
            "scope": scope_of(&[topic]),
            "question": question,
            "input_key": key,
        })
    }

    /// The arguments of a call that approves the newest proposal, on the
    /// version that stands.
    async fn approve(&self, statement: &str, key: &str) -> Value {
        let responsibility = self.standing().await;
        let proposal = self
            .proposals()
            .await
            .pop()
            .expect("a proposal was made on the responsibility");
        json!({
            "responsibility_id": responsibility.id,
            "expected_version": responsibility.version,
            "proposal_id": proposal.id,
            "verdict": "approved",
            "statement": statement,
            "input_key": key,
        })
    }
}

/// The mob `mob_id` of `host` as a request that names it resolves it: its
/// handle and its view of the WorkGraph.
async fn resolved_with_graph(
    host: &UnifiedRuntime,
    mob_id: &MobId,
) -> (MobHandle, WorkGraphService) {
    let mob = host
        .resolve_mob(Some(mob_id))
        .await
        .expect("a request that names the mob resolves it");
    let graph = mob
        .workgraph_service()
        .expect("the mob has a view of the launch's WorkGraph");
    (mob.mob_handle(), graph)
}

/// What an operator declares on the host's door is what a member rules on,
/// with the member's own tool, called by its model in its own turn. The
/// liaison's binding of a decider the host declared nothing for is refused and
/// records no decider; once the host declared the grant, the binding
/// records it and the decider's ruling is written with the reference of
/// that declaration. After a restart, with no request on the door, the
/// decider in the same seat rules again on the same reference. A decider
/// that was placed again before the restart holds nothing by its row in
/// the new seat: the liaison's binding of it is refused, its ruling writes
/// nothing, the mob answers it no grant and the row reads not in force.
#[tokio::test]
async fn a_member_rules_with_its_own_tool_on_the_grant_the_host_declared_for_its_seat() {
    let stored = RegisterHost::with_workgraph_tools("tools");
    let model = Arc::new(ToolCaller::default());
    let (host, records, stores) = stored.launch_over_workgraph(&model, true).await;
    let second = format!("register-rows-ruling-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": workers_with_workgraph_tools(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    let (mob, graph) = resolved_with_graph(&host, &second_id).await;
    seat(&mob, &["liaison", "chair", "clerk"]).await;
    let liaison = key_of(&mob, "liaison");
    let cut = held_item(&graph, &liaison, "the cut").await;
    let notes = held_item(&graph, &liaison, "the notes").await;
    let of_the_cut = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &cut,
    };
    let of_the_notes = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &notes,
    };

    // The liaison opens a responsibility for each item with its own tool.
    for (call, work) in [
        ("liaison-opens-the-cut", &cut),
        ("liaison-opens-the-notes", &notes),
    ] {
        let called = member_calls(
            &mob,
            &model,
            "liaison",
            call,
            "workgraph_register_open",
            json!({ "work_id": work, "input_key": call }),
        )
        .await;
        let register = RegisterOf {
            store: stores.register(),
            graph: &graph,
            work,
        };
        assert_eq!(
            called.refusal(),
            None,
            "the liaison's call was answered and not refused: {called:?}"
        );
        assert!(
            register.responsibility().await.is_some(),
            "the liaison's own tool opens the responsibility: {called:?}"
        );
    }

    // A decider the host declared nothing for is not bound.
    let unbound = of_the_cut
        .bind(
            &mob,
            "chair",
            "release.cut",
            "liaison-binds-the-chair-undeclared",
        )
        .await;
    let called = member_calls(
        &mob,
        &model,
        "liaison",
        "liaison-binds-the-chair-undeclared",
        "workgraph_register_bind_decider",
        unbound,
    )
    .await;
    assert_eq!(
        called.refusal().as_deref(),
        Some("authority_not_live"),
        "the binding was made and refused for want of a grant: {called:?}"
    );
    assert!(
        of_the_cut.standing().await.decider.is_none(),
        "no decider is recorded on the liaison's word alone: {called:?}"
    );

    // The operator declares who decides, on the host's door. A reference is
    // the name with the record's revision at the declaration.
    for (name, member, work, topic, reference) in [
        (
            "release-chair",
            "chair",
            &cut,
            "release.cut",
            "release-chair@1",
        ),
        (
            "release-clerk",
            "clerk",
            &notes,
            "release.notes",
            "release-clerk@2",
        ),
    ] {
        let declared = door(
            &host,
            REGISTER_GRANT_DECLARE_METHOD,
            json!({
                "mob_id": second,
                "name": name,
                "member": member,
                "work_id": work,
                "scope": [topic],
            }),
        )
        .await;
        assert!(served(&declared), "{declared}");
        assert_eq!(
            declared["result"]["grant"]["reference"],
            json!(reference),
            "{declared}"
        );
    }
    let chair = party_now(&mob, "chair").await;
    let first_clerk = party_now(&mob, "clerk").await;

    // The liaison binds each decider and asks its first question.
    for (register, decider, topic, tag, reference) in [
        (
            &of_the_cut,
            "chair",
            "release.cut",
            "cut",
            "release-chair@1",
        ),
        (
            &of_the_notes,
            "clerk",
            "release.notes",
            "notes",
            "release-clerk@2",
        ),
    ] {
        let call = format!("liaison-binds-the-decider-of-the-{tag}");
        let bind = register.bind(&mob, decider, topic, &call).await;
        let called = member_calls(
            &mob,
            &model,
            "liaison",
            &call,
            "workgraph_register_bind_decider",
            bind,
        )
        .await;
        let binding =
            register.standing().await.decider.unwrap_or_else(|| {
                panic!("the declared decider of the {tag} is bound: {called:?}")
            });
        assert_eq!(
            binding.grant.reference.as_str(),
            reference,
            "the binding rests on the host's declaration"
        );
        let call = format!("liaison-asks-about-the-{tag}");
        let propose = register.propose(topic, "Friday?", &call).await;
        let called = member_calls(
            &mob,
            &model,
            "liaison",
            &call,
            "workgraph_register_propose",
            propose,
        )
        .await;
        assert_eq!(register.proposals().await.len(), 1, "{called:?}");
    }
    assert_eq!(
        of_the_cut
            .standing()
            .await
            .decider
            .map(|binding| binding.party),
        Some(chair.clone())
    );

    // The chair rules with its own tool, on the grant the host declared.
    let approve = of_the_cut.approve("Friday.", "chair-rules-first").await;
    let called = member_calls(
        &mob,
        &model,
        "chair",
        "chair-rules-first",
        "workgraph_register_rule",
        approve,
    )
    .await;
    let rulings = of_the_cut.rulings().await;
    assert_eq!(
        rulings.len(),
        1,
        "the chair's ruling is written: {called:?}"
    );
    assert_eq!(rulings[0].grant.reference.as_str(), "release-chair@1");

    // A second question for after the restart, and a clerk placed again
    // before it.
    let propose = of_the_cut
        .propose(
            "release.cut",
            "Or Monday?",
            "liaison-asks-again-about-the-cut",
        )
        .await;
    let called = member_calls(
        &mob,
        &model,
        "liaison",
        "liaison-asks-again-about-the-cut",
        "workgraph_register_propose",
        propose,
    )
    .await;
    assert_eq!(of_the_cut.proposals().await.len(), 2, "{called:?}");
    mob.respawn(AgentIdentity::from("clerk"), None)
        .await
        .expect("the clerk is placed again");
    let clerk = party_now(&mob, "clerk").await;
    assert_ne!(clerk, first_clerk, "the clerk sits in another seat");
    drop(of_the_cut);
    drop(of_the_notes);
    drop(mob);
    drop(graph);
    drop(stores);
    end(host, records).await;

    // The host starts again over the same state directory. No request is
    // made on its door for the chair.
    let (host, records, stores) = stored.launch_over_workgraph(&model, true).await;
    let (mob, graph) = resolved_with_graph(&host, &second_id).await;
    let of_the_cut = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &cut,
    };
    let of_the_notes = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &notes,
    };
    assert_eq!(party_now(&mob, "chair").await, chair);
    let approve = of_the_cut
        .approve("Monday.", "chair-rules-after-the-restart")
        .await;
    let called = member_calls(
        &mob,
        &model,
        "chair",
        "chair-rules-after-the-restart",
        "workgraph_register_rule",
        approve,
    )
    .await;
    let rulings = of_the_cut.rulings().await;
    assert_eq!(
        rulings.len(),
        2,
        "the chair, in the seat the grant was declared for, rules after the restart: {called:?}"
    );
    assert_eq!(rulings[1].grant.reference.as_str(), "release-chair@1");

    // The clerk's new seat holds nothing by the row: the mob answers it no
    // grant, the liaison cannot bind it, and its ruling writes nothing.
    assert_eq!(party_now(&mob, "clerk").await, clerk);
    assert_eq!(
        grant_answer(&mob, &clerk, notes.as_str(), &["release.notes"]).await,
        GrantAnswer::NotGranted,
        "the restart declared nothing for the seat the clerk holds now"
    );
    let bind = of_the_notes
        .bind(
            &mob,
            "clerk",
            "release.notes",
            "liaison-binds-the-clerk-in-its-new-seat",
        )
        .await;
    let called = member_calls(
        &mob,
        &model,
        "liaison",
        "liaison-binds-the-clerk-in-its-new-seat",
        "workgraph_register_bind_decider",
        bind,
    )
    .await;
    assert_eq!(
        called.refusal().as_deref(),
        Some("authority_not_live"),
        "the binding of the clerk's new seat was made and refused for want of a grant: \
         {called:?}"
    );
    assert_eq!(
        of_the_notes
            .standing()
            .await
            .decider
            .map(|binding| binding.party),
        Some(first_clerk),
        "the binding still names the seat the grant was declared for: {called:?}"
    );
    let approve = of_the_notes
        .approve("Friday.", "clerk-rules-in-its-new-seat")
        .await;
    let called = member_calls(
        &mob,
        &model,
        "clerk",
        "clerk-rules-in-its-new-seat",
        "workgraph_register_rule",
        approve,
    )
    .await;
    assert_eq!(
        called.refusal().as_deref(),
        Some("responsibility_not_found"),
        "the ruling of the clerk's new seat was made and refused: the new seat is no party \
         of the responsibility, and the register answers it as it answers a stranger: \
         {called:?}"
    );
    assert_eq!(
        of_the_notes.rulings().await.len(),
        0,
        "a ruling of the clerk's new seat writes nothing: {called:?}"
    );
    let read = door(
        &host,
        REGISTER_DECLARED_GET_METHOD,
        json!({ "mob_id": second }),
    )
    .await;
    let standing_of = |name: &str| {
        read["result"]["grants"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["name"] == json!(name)))
            .map(|row| (row["standing"].clone(), row["reason"].clone()))
    };
    assert_eq!(
        standing_of("release-chair"),
        Some((json!("in_force"), Value::Null)),
        "{read}"
    );
    assert_eq!(
        standing_of("release-clerk"),
        Some((json!("not_in_force"), json!("seat_ended"))),
        "{read}"
    );
    drop(of_the_cut);
    drop(of_the_notes);
    drop(mob);
    drop(graph);
    drop(stores);
    shut_down(&host, &[&second_id]).await;
    drop(host);
    drop(records);
}

/// The register's tools are the launch's own choice, made anew by each
/// launch, and nothing else implies them. A launch that did not ask offers
/// its members none: an operator's declaration on its door is served and
/// stands, and the liaison's call of a register tool still opens nothing. The
/// next launch over the same state directory asks, and the same member's
/// same call opens the responsibility.
#[tokio::test]
async fn a_launch_that_did_not_ask_offers_its_members_no_register_tool() {
    the_register_tools_are_offered_only_where_the_launch_has_the_register_store(
        "tools-unasked",
        None,
    )
    .await;
}

/// A launch whose WorkGraph store its embedder injected bare has no
/// register store to give, whatever else it composes: its members are
/// offered no register tool, and a member's call opens nothing. The
/// embedder that hands the register store of that same graph in offers
/// them.
#[tokio::test]
async fn a_launch_over_a_bare_injected_workgraph_store_offers_no_register_tool() {
    the_register_tools_are_offered_only_where_the_launch_has_the_register_store(
        "tools-injected",
        Some(WorkGraphStores::ephemeral()),
    )
    .await;
}

/// A launch for the two rows above, with the WorkGraph's stores as the
/// rows read them: over the launch's own store file, or over `injected`,
/// the stores an embedder keeps itself.
async fn launch_with_or_without_the_register_store(
    stored: &RegisterHost,
    model: &Arc<ToolCaller>,
    injected: Option<&WorkGraphStores>,
    register_tools: bool,
) -> (UnifiedRuntime, Arc<SqliteMetadataStore>, WorkGraphStores) {
    match injected {
        Some(stores) => {
            let (host, records) = stored
                .launch_over_injected_store(model, stores, register_tools)
                .await;
            (host, records, stores.clone())
        }
        None => stored.launch_over_workgraph(model, register_tools).await,
    }
}

async fn the_register_tools_are_offered_only_where_the_launch_has_the_register_store(
    tag: &str,
    injected: Option<WorkGraphStores>,
) {
    let stored = RegisterHost::with_workgraph_tools(tag);
    let model = Arc::new(ToolCaller::default());
    let (host, records, stores) =
        launch_with_or_without_the_register_store(&stored, &model, injected.as_ref(), false).await;
    let second = format!("register-rows-unasked-{}", uuid::Uuid::new_v4().simple());
    let second_id = MobId::from(second.as_str());
    let made = door(
        &host,
        "meta/mobs/create",
        json!({ "mob_config": workers_with_workgraph_tools(&second) }),
    )
    .await;
    assert!(served(&made), "the host creates the second mob: {made}");
    let (mob, graph) = resolved_with_graph(&host, &second_id).await;
    seat(&mob, &["liaison"]).await;
    let plan = held_item(&graph, &key_of(&mob, "liaison"), "the plan").await;
    let declared = door(
        &host,
        REGISTER_GRANT_DECLARE_METHOD,
        json!({
            "mob_id": second,
            "name": "plan-lead",
            "member": "liaison",
            "work_id": plan,
            "scope": ["plan"],
        }),
    )
    .await;
    assert!(served(&declared), "{declared}");
    let called = member_calls(
        &mob,
        &model,
        "liaison",
        "liaison-opens-unasked",
        "workgraph_register_open",
        json!({ "work_id": plan, "input_key": "liaison-opens-unasked" }),
    )
    .await;
    let of_the_plan = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &plan,
    };
    // The model made the call, and the request that had it make the call
    // offered it the WorkGraph's item tools and no register tool.
    assert!(
        called.offered.iter().any(|name| name == "workgraph_get"),
        "the member has the WorkGraph's item tools: {called:?}"
    );
    assert_eq!(
        called.register_tools(),
        Vec::<&str>::new(),
        "a launch that did not ask offers its members no register tool: {called:?}"
    );
    assert!(
        of_the_plan.responsibility().await.is_none(),
        "a launch that did not ask offers no register tool, so the call opens nothing: {called:?}"
    );
    drop(of_the_plan);
    drop(mob);
    drop(graph);
    drop(stores);
    end(host, records).await;

    let (host, records, stores) =
        launch_with_or_without_the_register_store(&stored, &model, injected.as_ref(), true).await;
    let (mob, graph) = resolved_with_graph(&host, &second_id).await;
    let called = member_calls(
        &mob,
        &model,
        "liaison",
        "liaison-opens-asked",
        "workgraph_register_open",
        json!({ "work_id": plan, "input_key": "liaison-opens-asked" }),
    )
    .await;
    let of_the_plan = RegisterOf {
        store: stores.register(),
        graph: &graph,
        work: &plan,
    };
    let load = model
        .made("load-liaison-opens-asked")
        .unwrap_or_else(|| panic!("load the deferred tool before the call: {called:?}"));
    assert!(
        load.register_tools().is_empty(),
        "no register schema before load"
    );
    assert!(
        !load.answered().0,
        "the catalog admits the requested tool: {load:?}"
    );
    assert_eq!(
        called.register_tools(),
        ["workgraph_register_open"],
        "only the loaded register tool is offered: {called:?}"
    );
    assert_eq!(
        called.refusal(),
        None,
        "the liaison's call was answered and not refused: {called:?}"
    );
    let opened = of_the_plan
        .responsibility()
        .await
        .unwrap_or_else(|| panic!("the launch asked, and the liaison's call opens: {called:?}"));
    assert_eq!(opened.responsible, party_now(&mob, "liaison").await);
    drop(of_the_plan);
    drop(mob);
    drop(graph);
    drop(stores);
    shut_down(&host, &[&second_id]).await;
    drop(host);
    drop(records);
}
