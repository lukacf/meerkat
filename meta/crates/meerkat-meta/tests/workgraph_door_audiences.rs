//! The WorkGraph pull methods (`meta/workgraph/*`) at a launch whose
//! WorkGraph value says something of named audiences.
//!
//! A signed-in Console caller is answered as itself: it reads and writes the
//! items the host gives it and nothing of any other, and it is the actor of
//! what it writes. A Console caller with no sign-in belongs to no audience.
//! The host's own stdin door reads the value as it was handed in. A launch
//! that says nothing of audiences answers every caller as it always has.
//! A Console shared by several runtimes answers its caller as the runtime's
//! own Console does. A caller whose audience membership the host could not
//! read is answered as a caller of no audience, and every answer and
//! refusal made for it says so.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use meerkat::{
    AgentFactory, Config, CreateWorkItemRequest, WorkAudience, WorkGraphAudienceGrant,
    WorkGraphAudienceMembership, WorkGraphCommitNotice, WorkGraphCommitObserver,
    WorkGraphCommitOrigin, WorkGraphError, WorkGraphService, WorkGraphStore, WorkItem,
    WorkNamespace, WorkOwnerKey, build_ephemeral_service,
};
use meerkat_client::TestClient;
use meerkat_meta::access::{
    ACTION_WORKGRAPH_MANAGE, ACTION_WORKGRAPH_VIEW, AccessControlConfig, AccessController,
    AccessRule,
};
use meerkat_meta::{
    AllowAllConsoleVisibilityPolicy, AuthPolicy, AuthProvider, BigQueryNaming, ConsolePolicy,
    ConsoleRuntimeRegistration, DiscoverySpec, MetaConfig, MetaConsoleAggregator,
    MobBootstrapOptions, MobBootstrapSpec, RuntimeDecisionInputs, RuntimeDecisionState,
    RuntimeOpsPolicy, TrustedOidcRuntimeConfig, UnifiedRuntime, build_runtime_decision_state,
    console_json_router_with_aggregator_and_access, handle_unified_rpc_json,
};
use meerkat_mob::{MobDefinition, MobStorage};
use serde_json::{Value, json};
use tower::ServiceExt;

/// A person the host puts in the audience `finance` where it installs a
/// membership source.
const MEMBER: &str = "alice@example.test";
/// A person the host puts in no audience.
const OUTSIDER: &str = "bob@example.test";
/// An access administrator of the Console. Only the reconciliation control
/// explicitly puts this person in the goal's audience.
const ADMINISTRATOR: &str = "admin@example.test";
/// The title of the item that is confidential to `finance`.
const CONFIDENTIAL_TITLE: &str = "the acquisition's price";
/// The title of the item that has no audience.
const OPEN_TITLE: &str = "the quarter's plan";
/// An id that names no item.
const NAMES_NOTHING: &str = "no-such-item";

/// Each launch has a mob id of its own, so that rows run in one process do
/// not meet on one supervisor route.
static NEXT_LAUNCH: AtomicU64 = AtomicU64::new(0);

/// What the launch's WorkGraph value says of audiences.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    /// Nothing: a deployment that configures no audience.
    Nothing,
    /// The host's own reach, set on the value by hand.
    AReachSetByHand,
    /// A membership source that puts [`MEMBER`] in `finance` and nobody
    /// else in any audience.
    AMembershipSource,
    /// A grant the host set on the value by hand that names no audience:
    /// the host said something of audiences and gave the value none.
    AGrantThatNamesNoAudience,
    /// A membership source that cannot be read: it answers no caller.
    ASourceThatCannotBeRead,
}

/// The one principal the host puts in `finance` for this launch.
struct InFinance(&'static str);

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for InFinance {
    async fn grant_for(
        &self,
        caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        Ok(
            if *caller == WorkOwnerKey::principal(self.0).expect("the member's key") {
                WorkGraphAudienceGrant::member_of([finance()])
            } else {
                WorkGraphAudienceGrant::outside_every_audience()
            },
        )
    }
}

/// A host's membership source at a time it cannot be read: whoever is
/// asked for, it has no answer.
struct CannotBeRead;

#[async_trait::async_trait]
impl WorkGraphAudienceMembership for CannotBeRead {
    async fn grant_for(
        &self,
        _caller: &WorkOwnerKey,
    ) -> Result<WorkGraphAudienceGrant, WorkGraphError> {
        Err(WorkGraphError::Store(
            "the host's membership source is not reachable".to_string(),
        ))
    }
}

/// Keeps the origin of every write the launch's WorkGraph value is told
/// of, with the item the write names: who each write through a door of
/// the launch is attributed to.
#[derive(Default)]
struct ToldOrigins {
    origins: Mutex<Vec<(String, WorkGraphCommitOrigin)>>,
}

impl ToldOrigins {
    /// The origins of the writes told of that name `item`, in order.
    fn of(&self, item: &str) -> Vec<WorkGraphCommitOrigin> {
        self.origins
            .lock()
            .expect("told origins")
            .iter()
            .filter(|(named, _)| named == item)
            .map(|(_, origin)| origin.clone())
            .collect()
    }
}

impl WorkGraphCommitObserver for ToldOrigins {
    fn committed(&self, notice: WorkGraphCommitNotice) {
        self.origins.lock().expect("told origins").push((
            notice.item_id().as_str().to_string(),
            notice.origin().clone(),
        ));
    }
}

fn finance() -> WorkAudience {
    WorkAudience::new("finance").expect("an audience name")
}

/// The decisions of a console that takes the tokens [`bearer`] signs for
/// the people of these rows. The issuer is a development host: a
/// console honors a token signed with a shared secret for no other.
fn decisions(require_app_auth: bool) -> RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "workgraph_door_audiences".to_string(),
            table: "events".to_string(),
        },
        trusted_meta_toml: "modules = []\n".to_string(),
        auth: AuthPolicy {
            default_provider: AuthProvider::GoogleOAuth,
            email_allowlist: vec![MEMBER.to_string(), OUTSIDER.to_string(), ADMINISTRATOR.to_string()],
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.localhost","jwks_uri":"https://trusted.meta.localhost/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json:
                r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                    .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: ConsolePolicy {
            require_app_auth,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state")
}

/// A bearer token of the issuer [`decisions`] trusts, for the person
/// `subject`.
fn bearer(subject: &str) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    header.kid = Some("kid-current".to_string());
    jsonwebtoken::encode(
        &header,
        &json!({
            "iss": "https://trusted.meta.localhost",
            "aud": "meerkat-console",
            "sub": subject,
            "email": subject,
            "provider": "google_oauth",
            "exp": 4_000_000_000_u64,
        }),
        &jsonwebtoken::EncodingKey::from_secret(b"phase7-trusted-current-secret"),
    )
    .expect("signed fixture token")
}

/// Every signed-in person may view and manage the WorkGraph: what a caller
/// is answered below is decided by the item's audience and by nothing of
/// the Console's access rules.
fn everyone_views_and_manages() -> AccessController {
    AccessController::new(AccessControlConfig {
        enabled: true,
        admins: vec![ADMINISTRATOR.to_string()],
        rules: vec![AccessRule {
            id: "workgraph-view-and-manage".to_string(),
            actions: vec![
                ACTION_WORKGRAPH_VIEW.to_string(),
                ACTION_WORKGRAPH_MANAGE.to_string(),
            ],
            ..AccessRule::default()
        }],
        ..AccessControlConfig::default()
    })
    .expect("access controller")
}

/// A launch and what the host wrote into its WorkGraph before any caller
/// asked: one item confidential to `finance` and one with no audience.
struct Launch {
    _dir: tempfile::TempDir,
    runtime: Arc<UnifiedRuntime>,
    /// The reference app of the launch, with sign-in required or not as the
    /// row asked.
    app: axum::Router,
    /// The host's own value over the launch's store: every audience, and
    /// the right to set `finance`. No door of the launch reads through it.
    host: WorkGraphService,
    /// Who each write through the launch's own value was attributed to.
    told: Arc<ToldOrigins>,
    confidential: WorkItem,
    open: WorkItem,
}

/// Launch a runtime whose WorkGraph value says `says` of audiences, over a
/// store the host opted into named audiences, and have the host write the
/// two items through a value of its own with every audience.
async fn launch(says: Says, require_app_auth: bool) -> Launch {
    let mob_id = format!(
        "workgraph-door-audiences-{}",
        NEXT_LAUNCH.fetch_add(1, Ordering::Relaxed)
    );
    let store = meerkat::MemoryWorkGraphStore::new();
    WorkGraphStore::opt_into_named_audiences(&store)
        .await
        .expect("the host's opt-in");
    let store: Arc<dyn WorkGraphStore> = Arc::new(store);
    let realm = meerkat_core::mob_realm_id(&mob_id).expect("the mob's realm");
    let in_the_launch_realm = || {
        WorkGraphService::with_scope(Arc::clone(&store), realm.as_str(), WorkNamespace::default())
    };
    // The host's own value: every audience, and the right to set this one.
    let host = in_the_launch_realm()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance()]));
    let handed_to_the_launch = match says {
        Says::Nothing => in_the_launch_realm(),
        Says::AReachSetByHand => in_the_launch_realm()
            .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance()])),
        Says::AMembershipSource => {
            in_the_launch_realm().with_audience_membership(Arc::new(InFinance(MEMBER)))
        }
        Says::AGrantThatNamesNoAudience => in_the_launch_realm()
            .with_audience_grant(WorkGraphAudienceGrant::outside_every_audience()),
        Says::ASourceThatCannotBeRead => {
            in_the_launch_realm().with_audience_membership(Arc::new(CannotBeRead))
        }
    };
    // The launch's value tells of every write made through it, and of no
    // write the host makes through its own value.
    let told = Arc::new(ToldOrigins::default());
    let handed_to_the_launch = handed_to_the_launch.with_commit_observer(told.clone());

    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime_with_graph(&dir, &mob_id, handed_to_the_launch, require_app_auth).await;
    let app = runtime.build_reference_app_router(decisions(require_app_auth));

    let confidential = host
        .create_with_audience(
            CreateWorkItemRequest {
                title: CONFIDENTIAL_TITLE.to_string(),
                ..Default::default()
            },
            finance(),
        )
        .await
        .expect("an item confidential to the audience");
    let open = host
        .create(CreateWorkItemRequest {
            title: OPEN_TITLE.to_string(),
            ..Default::default()
        })
        .await
        .expect("an item with no audience");
    Launch {
        _dir: dir,
        runtime: Arc::new(runtime),
        app,
        host,
        told,
        confidential,
        open,
    }
}

async fn runtime_with_graph(
    dir: &tempfile::TempDir,
    mob_id: &str,
    handed_to_the_launch: WorkGraphService,
    require_app_auth: bool,
) -> UnifiedRuntime {
    let session_path = dir.path().join("sessions");
    std::fs::create_dir_all(&session_path).expect("session path");
    let session_service = Arc::new(build_ephemeral_service(
        AgentFactory::new(&session_path).comms(true),
        Config::default(),
        8,
    ));
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.lead]
model = "gpt-5.5"

[profiles.lead.tools]
comms = true
"#
    ))
    .expect("mob definition");
    let mob_spec = MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
        .with_options(MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(TestClient::default())),
        })
        .with_workgraph_service(Some(handed_to_the_launch));
    let module_config = MetaConfig {
        modules: Vec::new(),
        discovery: DiscoverySpec {
            namespace: "workgraph-door-audiences".to_string(),
            modules: Vec::new(),
        },
        pre_spawn: Vec::new(),
    };
    let mut runtime = UnifiedRuntime::bootstrap(mob_spec, module_config, Duration::from_secs(2))
        .await
        .expect("runtime");
    if require_app_auth {
        runtime.set_access_controller(everyone_views_and_manages());
    }
    runtime
}

/// One call of the Console's RPC door, as the person `signed_in` or as a
/// caller with no sign-in. Answers the whole JSON-RPC response.
async fn console(
    app: &axum::Router,
    signed_in: Option<&str>,
    method: &str,
    params: Value,
) -> Value {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "door-audiences",
        "method": method,
        "params": params,
    });
    let mut request = Request::builder()
        .method("POST")
        .uri("/console/rpc")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(person) = signed_in {
        request = request.header(header::AUTHORIZATION, format!("Bearer {}", bearer(person)));
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(Body::from(payload.to_string()))
                .expect("request"),
        )
        .await
        .expect("console rpc response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the door dispatched the call"
    );
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    serde_json::from_slice(&body).expect("console rpc json")
}

/// One call of the host's own stdin door.
async fn stdin(runtime: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let request = json!({
        "jsonrpc": "2.0",
        "id": "door-audiences",
        "method": method,
        "params": params,
    })
    .to_string();
    let response =
        handle_unified_rpc_json(runtime, &request, Duration::from_secs(5), None, None).await;
    serde_json::from_str(&response).expect("rpc response json")
}

/// The key a Console shared by several runtimes gives the launch's runtime.
const SHARED_RUNTIME_KEY: &str = "repository";

/// A Console shared by several runtimes, with the launch's runtime
/// registered under [`SHARED_RUNTIME_KEY`]: the Console of a host that
/// serves more than one runtime from one page. It takes the tokens the
/// launch's own Console takes, and every signed-in person may view the
/// WorkGraph there. Its WorkGraph reads name the runtime by `runtime_key`
/// and are handed to that runtime's door.
fn shared_console(launch: &Launch) -> axum::Router {
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime(ConsoleRuntimeRegistration {
        runtime_key: SHARED_RUNTIME_KEY.to_string(),
        runtime: Arc::clone(&launch.runtime),
        identity_namespace: SHARED_RUNTIME_KEY.to_string(),
        visibility_policy: Arc::new(AllowAllConsoleVisibilityPolicy),
    });
    console_json_router_with_aggregator_and_access(
        decisions(true),
        aggregator,
        Some(everyone_views_and_manages()),
    )
}

/// `params` of a WorkGraph read at the shared Console: the read's own, and
/// the runtime the read is for.
fn at_the_shared_console(mut params: Value) -> Value {
    params["runtime_key"] = json!(SHARED_RUNTIME_KEY);
    params
}

/// The refusal a call was answered with, with the id the call named taken
/// out of it: two refusals that differ in nothing but the id each call
/// named are equal here.
fn refusal_without_its_id(response: &Value, id: &str) -> String {
    assert!(
        response.get("result").is_none_or(Value::is_null) && !response["error"].is_null(),
        "the call is refused: {response:#?}"
    );
    response["error"].to_string().replace(id, "<the id>")
}

/// What an answer says of the confidential item: its id, its title, the
/// name of its audience.
fn told_of_the_confidential_item(answer: &Value, launch: &Launch) -> Vec<&'static str> {
    let text = answer.to_string();
    let mut told = Vec::new();
    if text.contains(launch.confidential.id.as_str()) {
        told.push("its id");
    }
    if text.contains(CONFIDENTIAL_TITLE) {
        told.push("its title");
    }
    if text.contains("finance") {
        told.push("the name of its audience");
    }
    told
}

/// The reads of the door that answer a set of items, of their events or of
/// their facts.
const SET_READS: [&str; 5] = [
    "meta/workgraph/list",
    "meta/workgraph/snapshot",
    "meta/workgraph/ready",
    "meta/workgraph/events",
    "meta/workgraph/facts",
];

/// A signed-in person the host puts in no audience pulls nothing of an item
/// that is confidential to a named audience.
///
/// The launch was handed a WorkGraph value with the host's own reach set by
/// hand. That reach is the host's: a person who signs in at the Console is
/// answered as that person, and a read that names the item answers exactly
/// what a read of an id that names nothing answers, so that the refusal
/// itself tells nothing. The host's own stdin door still reads the item.
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_caller_outside_an_items_audience_pulls_nothing_of_it() {
    let launch = launch(Says::AReachSetByHand, true).await;
    let id = launch.confidential.id.as_str();

    // The row's premise: the launch's value reads the item.
    let as_the_host = stdin(&launch.runtime, "meta/workgraph/get", json!({ "id": id })).await;
    assert_eq!(
        as_the_host["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "{as_the_host:#?}"
    );

    let told = told_a_caller_outside_the_audience(&launch, Some(OUTSIDER)).await;
    assert!(
        told.is_empty(),
        "a person outside the item's audience was told of it: {told:#?}"
    );
    launch.runtime.shutdown().await;
}

/// Every read of the door as `caller` makes it, and what each told the
/// caller of the confidential item: nothing, where the door answers the
/// caller as a reader outside the item's audience. A read that names the
/// item answers exactly what a read of an id that names nothing answers, so
/// that the refusal itself tells nothing. A read of a set answers without
/// the item, and still with the item that has no audience.
async fn told_a_caller_outside_the_audience(
    launch: &Launch,
    caller: Option<&str>,
) -> Vec<(&'static str, String)> {
    let id = launch.confidential.id.as_str();
    let mut told = Vec::new();

    let named = console(
        &launch.app,
        caller,
        "meta/workgraph/get",
        json!({ "id": id }),
    )
    .await;
    let names_nothing = console(
        &launch.app,
        caller,
        "meta/workgraph/get",
        json!({ "id": NAMES_NOTHING }),
    )
    .await;
    if !named["result"].is_null() {
        told.push(("meta/workgraph/get", "the item".to_string()));
    } else if refusal_without_its_id(&named, id)
        != refusal_without_its_id(&names_nothing, NAMES_NOTHING)
    {
        told.push((
            "meta/workgraph/get",
            "a refusal that is not the one an id that names nothing gets".to_string(),
        ));
    }

    for method in SET_READS {
        let answer = console(&launch.app, caller, method, json!({})).await;
        assert!(answer["error"].is_null(), "{method}: {answer:#?}");
        let of_the_item = told_of_the_confidential_item(&answer, launch);
        if !of_the_item.is_empty() {
            told.push((method, of_the_item.join(", ")));
        }
        assert!(
            answer.to_string().contains(launch.open.id.as_str()),
            "{method} still answers the item that has no audience: {answer:#?}"
        );
    }
    told
}

/// A write that names an item outside the caller's audience answers exactly
/// what the same write answers for an id that names nothing, and changes
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_that_names_an_item_outside_the_callers_audience_answers_as_for_an_id_that_names_nothing()
 {
    let launch = launch(Says::AReachSetByHand, true).await;
    let id = launch.confidential.id.as_str();
    let update = |id: &str| {
        json!({
            "id": id,
            "expected_revision": launch.confidential.revision,
            "title": "retitled by a person outside its audience",
        })
    };

    let named = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/update",
        update(id),
    )
    .await;
    let names_nothing = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/update",
        update(NAMES_NOTHING),
    )
    .await;
    assert!(
        named["result"].is_null(),
        "a person outside the item's audience wrote the item: {named:#?}"
    );
    assert_eq!(
        refusal_without_its_id(&named, id),
        refusal_without_its_id(&names_nothing, NAMES_NOTHING),
        "a write that names the item answers what a write to an id that names nothing answers"
    );

    let as_the_host = stdin(&launch.runtime, "meta/workgraph/get", json!({ "id": id })).await;
    assert_eq!(
        as_the_host["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "the item is as the host wrote it: {as_the_host:#?}"
    );
    assert_eq!(
        as_the_host["result"]["item"]["revision"],
        json!(launch.confidential.revision),
        "{as_the_host:#?}"
    );
    launch.runtime.shutdown().await;
}

/// A signed-in person the host's membership source puts in an item's
/// audience pulls the item, and writes it.
///
/// The launch was handed a WorkGraph value with a membership source. A
/// source answers for a bound caller only, so a door that reads through the
/// value as it is answers a member nothing of its own audience's items. A
/// person the source puts in no audience stays answered as for an id that
/// names nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_member_of_an_items_audience_pulls_and_writes_the_item() {
    let launch = launch(Says::AMembershipSource, true).await;
    let id = launch.confidential.id.as_str();

    let pulled = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/get",
        json!({ "id": id }),
    )
    .await;
    assert_eq!(
        pulled["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "a member of the item's audience is answered the item: {pulled:#?}"
    );
    for method in SET_READS {
        let answer = console(&launch.app, Some(MEMBER), method, json!({})).await;
        assert!(
            answer.to_string().contains(id),
            "{method} answers a member the item of its audience: {answer:#?}"
        );
    }
    let written = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/update",
        json!({
            "id": id,
            "expected_revision": launch.confidential.revision,
            "title": "the acquisition's price, agreed",
        }),
    )
    .await;
    assert_eq!(
        written["result"]["item"]["title"],
        json!("the acquisition's price, agreed"),
        "a member of the item's audience writes the item: {written:#?}"
    );

    // The person the source puts in no audience.
    let named = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/get",
        json!({ "id": id }),
    )
    .await;
    let names_nothing = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/get",
        json!({ "id": NAMES_NOTHING }),
    )
    .await;
    assert_eq!(
        refusal_without_its_id(&named, id),
        refusal_without_its_id(&names_nothing, NAMES_NOTHING),
        "a person outside the audience is answered as for an id that names nothing"
    );
    launch.runtime.shutdown().await;
}

/// On a launch that says something of audiences, a Console write names the
/// person who signed in as the actor of the events it appends.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_write_names_its_signed_in_caller_as_the_actor_of_its_events() {
    for says in [Says::AReachSetByHand, Says::AMembershipSource] {
        the_events_of_a_console_write_name_the_person_who_signed_in(says).await;
    }
}

/// A grant set on the value by hand that names no audience is the host's
/// word about audiences as any other grant set by hand is: a signed-in
/// caller of such a launch is bound as itself, and its write names it as
/// the actor of the events it appends.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_write_names_its_caller_where_the_grant_set_by_hand_names_no_audience() {
    the_events_of_a_console_write_name_the_person_who_signed_in(Says::AGrantThatNamesNoAudience)
        .await;
}

/// On a launch whose value says `says`, [`MEMBER`] creates an item at the
/// Console, and every event of that write names the person as its actor.
async fn the_events_of_a_console_write_name_the_person_who_signed_in(says: Says) {
    let launch = launch(says, true).await;
    let created = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/create",
        json!({ "title": "written at the Console" }),
    )
    .await;
    let written = created["result"]["item"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{says:?}: the item the person created: {created:#?}"))
        .to_string();

    let events = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/events",
        json!({}),
    )
    .await;
    let of_the_write: Vec<&Value> = events["result"]["events"]
        .as_array()
        .unwrap_or_else(|| panic!("{says:?}: events: {events:#?}"))
        .iter()
        .filter(|event| event["item_id"] == json!(written))
        .collect();
    assert!(
        !of_the_write.is_empty(),
        "{says:?}: the write's events are answered to its writer: {events:#?}"
    );
    for event in of_the_write {
        assert_eq!(
            event["actor"],
            json!({ "kind": "principal", "id": MEMBER }),
            "{says:?}: the actor of a Console write is the person who signed in: {event:#?}"
        );
    }
    launch.runtime.shutdown().await;
}

/// A Console caller with no sign-in belongs to no audience: on a launch
/// whose value holds the host's reach, it pulls nothing of an item that is
/// confidential to a named audience.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_caller_with_no_sign_in_pulls_nothing_of_an_item_with_an_audience() {
    let launch = launch(Says::AReachSetByHand, false).await;

    let told = told_a_caller_outside_the_audience(&launch, None).await;
    assert!(
        told.is_empty(),
        "a caller with no sign-in was told of an item with an audience: {told:#?}"
    );
    launch.runtime.shutdown().await;
}

/// The control of the rows above: a launch that says nothing of audiences
/// answers a signed-in person as it always has. The person reads every
/// item the store holds for a reader of no audience, writes, and the events
/// of a Console write carry no actor.
#[tokio::test(flavor = "multi_thread")]
async fn a_launch_that_says_nothing_of_audiences_answers_a_signed_in_caller_as_before() {
    let launch = launch(Says::Nothing, true).await;

    let open = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/get",
        json!({ "id": launch.open.id.as_str() }),
    )
    .await;
    assert_eq!(
        open["result"]["item"]["title"],
        json!(OPEN_TITLE),
        "{open:#?}"
    );
    // The store keeps audiences and the value states none: its readers
    // belong to no audience, signed in or not, as before.
    let named = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/get",
        json!({ "id": launch.confidential.id.as_str() }),
    )
    .await;
    assert!(named["result"].is_null(), "{named:#?}");

    let created = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/create",
        json!({ "title": "written at the Console" }),
    )
    .await;
    let written = created["result"]["item"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("the item the person created: {created:#?}"))
        .to_string();
    let events = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/events",
        json!({}),
    )
    .await;
    let of_the_write: Vec<&Value> = events["result"]["events"]
        .as_array()
        .unwrap_or_else(|| panic!("events: {events:#?}"))
        .iter()
        .filter(|event| event["item_id"] == json!(written))
        .collect();
    assert!(!of_the_write.is_empty(), "{events:#?}");
    for event in of_the_write {
        assert!(
            event.get("actor").is_none(),
            "the events of a Console write carry no actor on this launch: {event:#?}"
        );
    }
    launch.runtime.shutdown().await;
}

/// The control for the host's own door: the stdin door reads the launch's
/// value as it was handed in, whatever that value says of audiences.
#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_stdin_door_reads_the_value_as_it_was_handed_in() {
    // The host's reach, set by hand: the door reads the item.
    let launch_with_a_reach = launch(Says::AReachSetByHand, true).await;
    let read = stdin(
        &launch_with_a_reach.runtime,
        "meta/workgraph/get",
        json!({ "id": launch_with_a_reach.confidential.id.as_str() }),
    )
    .await;
    assert_eq!(
        read["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "{read:#?}"
    );
    launch_with_a_reach.runtime.shutdown().await;

    // A membership source: the door is bound to no caller, so it belongs
    // to no audience, as before.
    let launch_with_a_source = launch(Says::AMembershipSource, true).await;
    let id = launch_with_a_source.confidential.id.as_str();
    let named = stdin(
        &launch_with_a_source.runtime,
        "meta/workgraph/get",
        json!({ "id": id }),
    )
    .await;
    let names_nothing = stdin(
        &launch_with_a_source.runtime,
        "meta/workgraph/get",
        json!({ "id": NAMES_NOTHING }),
    )
    .await;
    assert_eq!(
        refusal_without_its_id(&named, id),
        refusal_without_its_id(&names_nothing, NAMES_NOTHING)
    );
    launch_with_a_source.runtime.shutdown().await;
}

/// A Console shared by several runtimes answers a signed-in member of an
/// item's audience the item, as the runtime's own Console does.
///
/// The shared Console hands a WorkGraph read to the door of the runtime the
/// read names. The door binds the person its Console authenticated for the
/// connection, so the shared Console hands that person on: a door that is
/// told of no caller answers every caller as one of no audience.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_shared_by_several_runtimes_answers_a_member_of_an_items_audience_the_item() {
    let launch = launch(Says::AMembershipSource, true).await;
    let shared = shared_console(&launch);
    let id = launch.confidential.id.as_str();

    let pulled = console(
        &shared,
        Some(MEMBER),
        "meta/workgraph/get",
        at_the_shared_console(json!({ "id": id })),
    )
    .await;
    assert_eq!(
        pulled["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "a member of the item's audience is answered the item at the shared Console: {pulled:#?}"
    );
    for method in SET_READS {
        let answer = console(
            &shared,
            Some(MEMBER),
            method,
            at_the_shared_console(json!({})),
        )
        .await;
        assert!(
            answer.to_string().contains(id),
            "{method} answers a member the item of its audience at the shared Console: \
             {answer:#?}"
        );
    }
    launch.runtime.shutdown().await;
}

/// The control of the row above: a person the host puts in no audience is
/// answered nothing of the item at the shared Console, and a read that
/// names it answers exactly what a read of an id that names nothing
/// answers. So it is where a membership source puts the person in no
/// audience, and where the launch's value holds a reach set by hand, which
/// no signed-in person takes.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_shared_by_several_runtimes_answers_a_person_outside_the_audience_nothing_of_it()
{
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        let shared = shared_console(&launch);
        let id = launch.confidential.id.as_str();

        let named = console(
            &shared,
            Some(OUTSIDER),
            "meta/workgraph/get",
            at_the_shared_console(json!({ "id": id })),
        )
        .await;
        let names_nothing = console(
            &shared,
            Some(OUTSIDER),
            "meta/workgraph/get",
            at_the_shared_console(json!({ "id": NAMES_NOTHING })),
        )
        .await;
        assert_eq!(
            refusal_without_its_id(&named, id),
            refusal_without_its_id(&names_nothing, NAMES_NOTHING),
            "{says:?}: a person outside the audience is answered as for an id that names nothing"
        );
        for method in SET_READS {
            let answer = console(
                &shared,
                Some(OUTSIDER),
                method,
                at_the_shared_console(json!({})),
            )
            .await;
            assert!(answer["error"].is_null(), "{says:?} {method}: {answer:#?}");
            let of_the_item = told_of_the_confidential_item(&answer, &launch);
            assert!(
                of_the_item.is_empty(),
                "{says:?}: {method} told a person outside the audience of the item at the \
                 shared Console: {of_the_item:?}"
            );
            assert!(
                answer.to_string().contains(launch.open.id.as_str()),
                "{says:?}: {method} still answers the item that has no audience: {answer:#?}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// A caller whose audience membership the host could not read is answered
/// as a caller of no audience, and every answer and every refusal made for
/// it says so, under the name and with the value the WorkGraph tools use
/// (`audience_membership`: `unreadable`): the caller's view may be
/// incomplete, so an id it was refused as unknown may name an item it is in
/// fact given.
///
/// The member is on every answer and refusal made for such a caller,
/// whatever was asked and whatever the store holds: a refusal that carried
/// it for some ids and not for others would tell those ids apart.
#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_membership_cannot_be_read_is_answered_as_of_no_audience_and_told_so() {
    let launch = launch(Says::ASourceThatCannotBeRead, true).await;
    let id = launch.confidential.id.as_str();

    // The caller reads what a caller of no audience reads.
    let told = told_a_caller_outside_the_audience(&launch, Some(MEMBER)).await;
    assert!(
        told.is_empty(),
        "a caller whose membership could not be read was told of an item with an audience: \
         {told:#?}"
    );

    // Each answer says that the caller's membership could not be read.
    let unreadable = json!("unreadable");
    for method in SET_READS {
        let answer = console(&launch.app, Some(MEMBER), method, json!({})).await;
        assert_eq!(
            answer["result"]["audience_membership"], unreadable,
            "{method}: {answer:#?}"
        );
    }
    let open = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/get",
        json!({ "id": launch.open.id.as_str() }),
    )
    .await;
    assert_eq!(
        open["result"]["item"]["title"],
        json!(OPEN_TITLE),
        "{open:#?}"
    );
    assert_eq!(
        open["result"]["audience_membership"], unreadable,
        "{open:#?}"
    );
    // So does each refusal, for the item the caller is not given and for an
    // id that names nothing alike.
    for named in [id, NAMES_NOTHING] {
        let refused = console(
            &launch.app,
            Some(MEMBER),
            "meta/workgraph/get",
            json!({ "id": named }),
        )
        .await;
        assert!(refused["result"].is_null(), "{refused:#?}");
        assert_eq!(
            refused["error"]["data"]["audience_membership"], unreadable,
            "a refusal says that the caller's membership could not be read: {refused:#?}"
        );
    }
    // And a refusal that carries no `data` of its own: a request the door
    // refuses for a parameter it does not take.
    let refused = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/get",
        json!({ "id": id, "realm_id": "another-realm" }),
    )
    .await;
    assert_eq!(refused["error"]["code"], json!(-32602), "{refused:#?}");
    assert_eq!(
        refused["error"]["data"],
        json!({ "audience_membership": "unreadable" }),
        "a refusal with no data of its own carries the member alone: {refused:#?}"
    );
    // And a write: one that is carried out, and one that is refused.
    let created = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/create",
        json!({ "title": "written while the source cannot be read" }),
    )
    .await;
    assert_eq!(
        created["result"]["item"]["title"],
        json!("written while the source cannot be read"),
        "such a caller writes an item that has no audience: {created:#?}"
    );
    assert_eq!(
        created["result"]["audience_membership"], unreadable,
        "{created:#?}"
    );
    let refused = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/update",
        json!({
            "id": id,
            "expected_revision": launch.confidential.revision,
            "title": "retitled while the source cannot be read",
        }),
    )
    .await;
    assert!(refused["result"].is_null(), "{refused:#?}");
    assert_eq!(
        refused["error"]["data"]["audience_membership"], unreadable,
        "{refused:#?}"
    );
    launch.runtime.shutdown().await;
}

/// The control of the row above: where the host's source answers, no answer
/// and no refusal says anything of its caller's membership, for a member of
/// the audience and for a person outside it.
#[tokio::test(flavor = "multi_thread")]
async fn no_answer_speaks_of_its_callers_membership_where_the_hosts_source_answers() {
    let launch = launch(Says::AMembershipSource, true).await;
    for who in [MEMBER, OUTSIDER] {
        let mut answers = Vec::new();
        for method in SET_READS {
            answers.push(console(&launch.app, Some(who), method, json!({})).await);
        }
        for named in [
            launch.confidential.id.as_str(),
            launch.open.id.as_str(),
            NAMES_NOTHING,
        ] {
            answers.push(
                console(
                    &launch.app,
                    Some(who),
                    "meta/workgraph/get",
                    json!({ "id": named }),
                )
                .await,
            );
        }
        for answer in answers {
            assert!(
                !answer.to_string().contains("audience_membership"),
                "{who}: an answer speaks of its caller's membership: {answer:#?}"
            );
        }
    }
    launch.runtime.shutdown().await;
}

/// A session no member of the launch holds: the target of the goals these
/// rows make.
const A_SESSION: &str = "0195c6f2-3b1a-7c4e-8d2f-5a6b7c8d9e0f";
/// The title of the goal that is confidential to `finance`.
const CONFIDENTIAL_GOAL_TITLE: &str = "close the acquisition";

/// A goal the host makes through its own value and moves into `finance`:
/// its item is confidential to the audience, and so is its attention
/// binding.
async fn a_goal_confidential_to_finance(launch: &Launch) -> meerkat::GoalCreateResult {
    make_finance_goal(&launch.host).await
}

async fn make_finance_goal(host: &WorkGraphService) -> meerkat::GoalCreateResult {
    let request: meerkat::GoalCreateRequest = serde_json::from_value(json!({
        "title": CONFIDENTIAL_GOAL_TITLE,
        "target": { "kind": "session", "session_id": A_SESSION },
    }))
    .expect("a goal request");
    let goal = host.create_goal(request).await.expect("the host's goal");
    host.set_audience(
        None,
        None,
        goal.item.id.clone(),
        goal.item.revision,
        Some(finance()),
    )
    .await
    .expect("the goal, moved into the audience");
    goal
}

/// A binding id that names no binding: `binding` with its last character
/// changed.
fn a_binding_id_that_names_nothing(binding: &str) -> String {
    let mut other = binding.to_string();
    let last = other.pop().expect("a binding id");
    other.push(if last == '0' { '1' } else { '0' });
    other
}

/// The two reads of the door that answer attention bindings,
/// `attention/list` and `goal/status`, answer a caller as itself, as the
/// reads of items do. A person outside a goal's audience reads nothing of
/// the goal's binding, and a status read that names the binding answers
/// that person exactly what it answers for a binding id that names nothing.
/// A member of the audience reads the binding and its status.
#[tokio::test(flavor = "multi_thread")]
async fn the_attention_and_goal_reads_answer_a_goal_of_an_audience_to_its_members_alone() {
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        let goal = a_goal_confidential_to_finance(&launch).await;
        let binding = goal.attention.binding_id.as_str().to_string();
        let names_nothing = a_binding_id_that_names_nothing(&binding);

        let listed = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/attention/list",
            json!({}),
        )
        .await;
        assert!(listed["error"].is_null(), "{says:?}: {listed:#?}");
        let text = listed.to_string();
        assert!(
            !text.contains(&binding)
                && !text.contains(goal.item.id.as_str())
                && !text.contains(CONFIDENTIAL_GOAL_TITLE),
            "{says:?}: attention/list told a person outside the goal's audience of it: \
             {listed:#?}"
        );
        let named = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/goal/status",
            json!({ "binding_id": binding }),
        )
        .await;
        let unknown = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/goal/status",
            json!({ "binding_id": names_nothing }),
        )
        .await;
        assert_eq!(
            refusal_without_its_id(&named, &binding),
            refusal_without_its_id(&unknown, &names_nothing),
            "{says:?}: goal/status answers a person outside the goal's audience as for a \
             binding id that names nothing"
        );

        // Where the host's source puts a person in the audience, that
        // person reads the binding and its status. A reach set by hand is
        // the host's own: no signed-in person takes it.
        if says == Says::AMembershipSource {
            let listed = console(
                &launch.app,
                Some(MEMBER),
                "meta/workgraph/attention/list",
                json!({}),
            )
            .await;
            assert!(
                listed.to_string().contains(&binding),
                "attention/list answers a member of the goal's audience its binding: \
                 {listed:#?}"
            );
            let status = console(
                &launch.app,
                Some(MEMBER),
                "meta/workgraph/goal/status",
                json!({ "binding_id": binding }),
            )
            .await;
            assert_eq!(
                status["result"]["item"]["id"],
                json!(goal.item.id.as_str()),
                "goal/status answers a member of the goal's audience: {status:#?}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// A write a signed-in person makes at the Console is attributed to that
/// person, whatever the launch's value says of audiences: the door names
/// the person its Console authenticated as the origin of the write, on the
/// copy it binds to the caller as on the value itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_write_is_attributed_to_the_person_who_signed_in_whatever_the_launch_says() {
    for says in [
        Says::Nothing,
        Says::AReachSetByHand,
        Says::AMembershipSource,
        Says::AGrantThatNamesNoAudience,
        Says::ASourceThatCannotBeRead,
    ] {
        let launch = launch(says, true).await;
        let created = console(
            &launch.app,
            Some(MEMBER),
            "meta/workgraph/create",
            json!({ "title": "written at the Console" }),
        )
        .await;
        let written = created["result"]["item"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{says:?}: the item the person created: {created:#?}"));
        let told = launch.told.of(written);
        assert!(!told.is_empty(), "{says:?}: the write was told of");
        for origin in told {
            assert_eq!(
                origin,
                WorkGraphCommitOrigin::Operator {
                    principal: MEMBER.to_string(),
                },
                "{says:?}: a Console write is attributed to the person who signed in"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// The calls of the door that name an item by its id, beside `update` with
/// the item's revision, each with what it sends for the item `id`: a write
/// with the item's revision and with a stale one, and a link from the item
/// and to it in each kind. `open` is an item the caller reads.
fn calls_that_name(
    id: &str,
    open: &str,
    revision: u64,
) -> Vec<(&'static str, &'static str, Value)> {
    let stale = revision + 40;
    vec![
        (
            "update with a stale revision",
            "meta/workgraph/update",
            json!({ "id": id, "expected_revision": stale, "title": "retitled" }),
        ),
        (
            "claim",
            "meta/workgraph/claim",
            json!({ "id": id, "expected_revision": revision }),
        ),
        (
            "claim with a stale revision",
            "meta/workgraph/claim",
            json!({ "id": id, "expected_revision": stale }),
        ),
        (
            "release",
            "meta/workgraph/release",
            json!({ "id": id, "expected_revision": revision }),
        ),
        (
            "close",
            "meta/workgraph/close",
            json!({ "id": id, "expected_revision": revision, "status": "completed" }),
        ),
        (
            "close with a stale revision",
            "meta/workgraph/close",
            json!({ "id": id, "expected_revision": stale, "status": "completed" }),
        ),
        (
            "block",
            "meta/workgraph/block",
            json!({ "id": id, "expected_revision": revision }),
        ),
        (
            "unblock",
            "meta/workgraph/unblock",
            json!({ "id": id, "expected_revision": revision }),
        ),
        (
            "evidence/add",
            "meta/workgraph/evidence/add",
            json!({
                "id": id,
                "expected_revision": revision,
                "evidence": { "kind": "note", "id": "a-note" },
            }),
        ),
        (
            "link from the item, related",
            "meta/workgraph/link",
            json!({ "kind": "related", "from_id": id, "to_id": open }),
        ),
        (
            "link to the item, related",
            "meta/workgraph/link",
            json!({ "kind": "related", "from_id": open, "to_id": id }),
        ),
        (
            "link from the item, parent",
            "meta/workgraph/link",
            json!({ "kind": "parent", "from_id": id, "to_id": open }),
        ),
        (
            "link to the item, parent",
            "meta/workgraph/link",
            json!({ "kind": "parent", "from_id": open, "to_id": id }),
        ),
        (
            "link from the item, blocks",
            "meta/workgraph/link",
            json!({ "kind": "blocks", "from_id": id, "to_id": open }),
        ),
        (
            "link to the item, blocks",
            "meta/workgraph/link",
            json!({ "kind": "blocks", "from_id": open, "to_id": id }),
        ),
    ]
}

/// Every call of the door that names an item by its id answers a person
/// outside the item's audience exactly what the same call answers for an id
/// that names nothing, with the item's revision and with a stale one, and
/// changes nothing: the item is as the host wrote it, and no link was made.
#[tokio::test(flavor = "multi_thread")]
async fn every_call_that_names_an_item_outside_the_callers_audience_answers_as_for_an_unknown_id() {
    let launch = launch(Says::AReachSetByHand, true).await;
    let hidden = launch.confidential.id.as_str();
    let open = launch.open.id.as_str();
    let revision = launch.confidential.revision;

    let mut told = Vec::new();
    let named = calls_that_name(hidden, open, revision);
    let unknown = calls_that_name(NAMES_NOTHING, open, revision);
    for ((label, method, named), (_, _, unknown)) in named.into_iter().zip(unknown) {
        let named = console(&launch.app, Some(OUTSIDER), method, named).await;
        let unknown = console(&launch.app, Some(OUTSIDER), method, unknown).await;
        if !named["result"].is_null() {
            told.push((label, format!("the call was carried out: {named}")));
        } else if refusal_without_its_id(&named, hidden)
            != refusal_without_its_id(&unknown, NAMES_NOTHING)
        {
            told.push((
                label,
                format!(
                    "a refusal that is not the one an id that names nothing gets: {} against {}",
                    named["error"], unknown["error"]
                ),
            ));
        }
    }
    assert!(
        told.is_empty(),
        "calls that told a person outside the item's audience of it: {told:#?}"
    );

    let as_the_host = stdin(
        &launch.runtime,
        "meta/workgraph/get",
        json!({ "id": hidden }),
    )
    .await;
    assert_eq!(
        as_the_host["result"]["item"]["title"],
        json!(CONFIDENTIAL_TITLE),
        "the item is as the host wrote it: {as_the_host:#?}"
    );
    assert_eq!(
        as_the_host["result"]["item"]["revision"],
        json!(revision),
        "{as_the_host:#?}"
    );
    let snapshot = stdin(&launch.runtime, "meta/workgraph/snapshot", json!({})).await;
    assert!(
        snapshot["result"]["edges"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "no link was made: {snapshot:#?}"
    );
    launch.runtime.shutdown().await;
}

/// A session no member of the launch holds, other than [`A_SESSION`]: the
/// target the reassignments of these rows name.
const ANOTHER_SESSION: &str = "0195c6f2-3b1a-7c4e-8d2f-5a6b7c8d9e10";

/// The goal of `binding` as the host reads it through its own value: the
/// goal's item and its binding, whole.
async fn the_goal_as_the_host_reads_it(launch: &Launch, binding: &str) -> Value {
    let request: meerkat::GoalStatusRequest =
        serde_json::from_value(json!({ "binding_id": binding })).expect("a status request");
    let status = launch
        .host
        .goal_status(request)
        .await
        .expect("the host reads its goal");
    json!({ "item": status.item, "attention": status.attention })
}

/// The calls of the door that name an attention binding by its id, each
/// with what it sends for the binding `binding` at `revision`. `item` at
/// `item_revision` is the item the escalation names beside the binding.
/// The two reassignments are made onto a free target and onto the target
/// the goal of these rows holds ([`A_SESSION`]): the door reads whether a
/// target is occupied as the host and leaves the named binding out of that
/// read, so a binding the caller is not given must be answered before it.
fn calls_that_name_a_binding(
    binding: &str,
    revision: &Value,
    item: &str,
    item_revision: &Value,
) -> Vec<(&'static str, &'static str, Value)> {
    let moved = json!({ "kind": "session", "session_id": ANOTHER_SESSION });
    let its_own = json!({ "kind": "session", "session_id": A_SESSION });
    vec![
        (
            "attention/pause",
            "meta/workgraph/attention/pause",
            json!({ "binding_id": binding, "expected_revision": revision }),
        ),
        (
            "attention/pause with a deadline",
            "meta/workgraph/attention/pause",
            json!({
                "binding_id": binding,
                "expected_revision": revision,
                "until": "2099-01-01T00:00:00Z",
            }),
        ),
        (
            "attention/resume",
            "meta/workgraph/attention/resume",
            json!({ "binding_id": binding, "expected_revision": revision }),
        ),
        (
            "attention/reassign",
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding, "expected_revision": revision, "target": moved }),
        ),
        (
            "attention/reassign onto the target the goal holds",
            "meta/workgraph/attention/reassign",
            json!({ "binding_id": binding, "expected_revision": revision, "target": its_own }),
        ),
        (
            "attention/break_glass_reassign",
            "meta/workgraph/attention/break_glass_reassign",
            json!({
                "binding_id": binding,
                "expected_revision": revision,
                "reason": "the session is wedged",
                "target": moved,
            }),
        ),
        (
            "attention/break_glass_reassign onto the target the goal holds",
            "meta/workgraph/attention/break_glass_reassign",
            json!({
                "binding_id": binding,
                "expected_revision": revision,
                "reason": "the session is wedged",
                "target": its_own,
            }),
        ),
        (
            "goal/request_close",
            "meta/workgraph/goal/request_close",
            json!({ "binding_id": binding, "expected_revision": revision }),
        ),
        (
            "goal/confirm",
            "meta/workgraph/goal/confirm",
            json!({ "binding_id": binding, "expected_revision": revision }),
        ),
        (
            "policy/escalate through the binding",
            "meta/workgraph/policy/escalate",
            json!({
                "binding_id": binding,
                "id": item,
                "expected_revision": item_revision,
                "completion_policy": { "kind": "host_confirmed" },
            }),
        ),
    ]
}

/// Every call of the door that names an attention binding by its id answers
/// a person outside the audience of the binding's goal exactly what the same
/// call answers for a binding id that names nothing, and changes nothing:
/// the goal's item and its binding are as the host left them. So it is
/// where a membership source puts the person in no audience, and where the
/// launch's value holds a reach set by hand, which no signed-in person
/// takes.
#[tokio::test(flavor = "multi_thread")]
async fn every_call_that_names_a_binding_outside_the_callers_audience_answers_as_for_an_unknown_binding()
 {
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        let goal = a_goal_confidential_to_finance(&launch).await;
        let binding = goal.attention.binding_id.as_str().to_string();
        let names_nothing = a_binding_id_that_names_nothing(&binding);
        let item = goal.item.id.as_str().to_string();
        let as_the_host_left_it = the_goal_as_the_host_reads_it(&launch, &binding).await;
        let revision = as_the_host_left_it["attention"]["machine_state"]["revision"].clone();
        let item_revision = as_the_host_left_it["item"]["revision"].clone();
        assert!(
            revision.is_u64() && item_revision.is_u64(),
            "{says:?}: the row's premise: the goal as the host reads it states its two \
             revisions: {as_the_host_left_it:#?}"
        );

        let mut told = Vec::new();
        let named = calls_that_name_a_binding(&binding, &revision, &item, &item_revision);
        let unknown =
            calls_that_name_a_binding(&names_nothing, &revision, NAMES_NOTHING, &item_revision);
        for ((label, method, named), (_, _, unknown)) in named.into_iter().zip(unknown) {
            let named = console(&launch.app, Some(OUTSIDER), method, named).await;
            let unknown = console(&launch.app, Some(OUTSIDER), method, unknown).await;
            if !named["result"].is_null() {
                told.push((label, format!("the call was carried out: {named}")));
                continue;
            }
            let named = refusal_without_its_id(&named, &binding).replace(&item, "<the item>");
            let unknown = refusal_without_its_id(&unknown, &names_nothing)
                .replace(NAMES_NOTHING, "<the item>");
            if named != unknown {
                told.push((
                    label,
                    format!(
                        "a refusal that is not the one a binding id that names nothing gets: \
                         {named} against {unknown}"
                    ),
                ));
            }
        }
        assert!(
            told.is_empty(),
            "{says:?}: calls that told a person outside the goal's audience of its binding: \
             {told:#?}"
        );

        assert_eq!(
            the_goal_as_the_host_reads_it(&launch, &binding).await,
            as_the_host_left_it,
            "{says:?}: the goal's item and its binding are as the host left them"
        );
        launch.runtime.shutdown().await;
    }
}

/// An access administrator of the Console has no reach of its own into an
/// audience: only the host's membership source puts a caller in one. An
/// administrator the source puts in no audience reads nothing of an item
/// of an audience, and the Console's two recovery methods answer it, for
/// the binding of a goal of that audience, exactly what they answer for a
/// binding id that names nothing. So it is where a membership source puts
/// the administrator in no audience, and where the launch's value holds a
/// reach set by hand, which no signed-in person takes, an administrator
/// included.
#[tokio::test(flavor = "multi_thread")]
async fn an_access_administrator_the_host_puts_in_no_audience_is_answered_as_any_caller_outside_it()
{
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        let id = launch.confidential.id.as_str();

        let named = console(
            &launch.app,
            Some(ADMINISTRATOR),
            "meta/workgraph/get",
            json!({ "id": id }),
        )
        .await;
        let names_nothing = console(
            &launch.app,
            Some(ADMINISTRATOR),
            "meta/workgraph/get",
            json!({ "id": NAMES_NOTHING }),
        )
        .await;
        assert_eq!(
            refusal_without_its_id(&named, id),
            refusal_without_its_id(&names_nothing, NAMES_NOTHING),
            "{says:?}: an administrator outside the audience is answered as for an id that \
             names nothing"
        );
        for method in SET_READS {
            let answer = console(&launch.app, Some(ADMINISTRATOR), method, json!({})).await;
            assert!(answer["error"].is_null(), "{says:?}: {method}: {answer:#?}");
            let of_the_item = told_of_the_confidential_item(&answer, &launch);
            assert!(
                of_the_item.is_empty(),
                "{says:?}: {method} told an administrator outside the audience of the item: \
                 {of_the_item:?}"
            );
        }

        let goal = a_goal_confidential_to_finance(&launch).await;
        let binding = goal.attention.binding_id.as_str().to_string();
        let unknown_binding = a_binding_id_that_names_nothing(&binding);
        let as_the_host_left_it = the_goal_as_the_host_reads_it(&launch, &binding).await;
        let revision = as_the_host_left_it["attention"]["machine_state"]["revision"].clone();
        let item_revision = as_the_host_left_it["item"]["revision"].clone();
        let recovery = |binding: &str| {
            vec![
                (
                    "attention/break_glass_reassign",
                    "meta/workgraph/attention/break_glass_reassign",
                    json!({
                        "binding_id": binding,
                        "expected_revision": revision,
                        "reason": "the session is wedged",
                        "target": { "kind": "session", "session_id": ANOTHER_SESSION },
                    }),
                ),
                (
                    "attention/reconcile",
                    "meta/workgraph/attention/reconcile",
                    json!({
                        "binding_id": binding,
                        "expected_revision": revision,
                        "item_revision": item_revision,
                        "starts": 0,
                        "reason": "the record is behind",
                    }),
                ),
            ]
        };
        // The row's premise: the reconciliation is an administrator's alone.
        // Another signed-in person is refused it before any binding is read.
        let refused_to_another = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/attention/reconcile",
            recovery(&unknown_binding)[1].2.clone(),
        )
        .await;
        assert_eq!(
            refused_to_another["error"]["data"]["kind"],
            json!("access_denied"),
            "{says:?}: {refused_to_another:#?}"
        );

        for ((label, method, named), (_, _, unknown)) in recovery(&binding)
            .into_iter()
            .zip(recovery(&unknown_binding))
        {
            let named = console(&launch.app, Some(ADMINISTRATOR), method, named).await;
            let unknown = console(&launch.app, Some(ADMINISTRATOR), method, unknown).await;
            assert!(
                named["result"].is_null(),
                "{says:?}: {label}: the call was carried out for an administrator outside the \
                 goal's audience: {named:#?}"
            );
            assert_ne!(
                unknown["error"]["data"]["kind"],
                json!("access_denied"),
                "{says:?}: {label}: the row's premise: the person is an administrator: \
                 {unknown:#?}"
            );
            assert_eq!(
                refusal_without_its_id(&named, &binding),
                refusal_without_its_id(&unknown, &unknown_binding),
                "{says:?}: {label}: an administrator outside the goal's audience is answered as \
                 for a binding id that names nothing"
            );
        }
        assert_eq!(
            the_goal_as_the_host_reads_it(&launch, &binding).await,
            as_the_host_left_it,
            "{says:?}: the goal's item and its binding are as the host left them"
        );
        launch.runtime.shutdown().await;
    }
}

/// A manager inside the audience needs no administrator grant to move a
/// binding. Naming a recipient does not make the recipient a member.
#[tokio::test(flavor = "multi_thread")]
async fn a_non_admin_in_the_audience_can_transfer_a_confidential_goal_without_granting_access() {
    let launch = launch(Says::AMembershipSource, true).await;
    let goal = a_goal_confidential_to_finance(&launch).await;
    let binding = goal.attention.binding_id.as_str();
    let before = the_goal_as_the_host_reads_it(&launch, binding).await;
    let target = json!({"kind": "owner", "owner_key": {"kind": "principal", "id": OUTSIDER}});
    let mut request = json!({
        "binding_id": binding,
        "expected_revision": before["attention"]["machine_state"]["revision"],
        "target": target,
        "reason": "  ",
    });
    let method = "meta/workgraph/attention/break_glass_reassign";
    let refused = console(&launch.app, Some(MEMBER), method, request.clone()).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused:#?}");
    request["reason"] = json!("the previous session has ended");
    let moved = console(&launch.app, Some(MEMBER), method, request).await;
    assert!(moved["error"].is_null(), "{moved:#?}");
    assert_eq!(moved["result"]["previous"]["status"]["state"], "superseded");
    let current = &moved["result"]["attention"];
    let id = current["binding_id"].as_str().expect("replacement binding");
    assert_ne!(id, binding);
    assert_eq!(current["target"]["owner_key"], target["owner_key"]);
    let after = the_goal_as_the_host_reads_it(&launch, id).await;
    assert_eq!(after["item"]["id"], before["item"]["id"]);
    let method = "meta/workgraph/goal/status";
    let named = json!({"binding_id": id});
    let member = console(&launch.app, Some(MEMBER), method, named.clone()).await;
    assert_eq!(member["result"]["item"]["title"], CONFIDENTIAL_GOAL_TITLE);
    for person in [OUTSIDER, ADMINISTRATOR] {
        let denied = console(&launch.app, Some(person), method, named.clone()).await;
        let absent = a_binding_id_that_names_nothing(id);
        let unknown = console(
            &launch.app,
            Some(person),
            method,
            json!({"binding_id": absent}),
        )
        .await;
        assert_eq!(
            refusal_without_its_id(&denied, id),
            refusal_without_its_id(&unknown, &absent)
        );
    }
    launch.runtime.shutdown().await;
}

/// The goal predates the ledger. Its record can be reconciled by the
/// administrator whom the host explicitly includes in its audience.
#[tokio::test(flavor = "multi_thread")]
async fn an_access_admin_in_the_audience_can_reconcile_a_confidential_goal() {
    let dir = tempfile::tempdir().expect("state");
    let witness = tempfile::tempdir().expect("witness outside state");
    let mob_id = format!(
        "workgraph-door-audiences-{}",
        NEXT_LAUNCH.fetch_add(1, Ordering::Relaxed)
    );
    let realm = meerkat_core::mob_realm_id(&mob_id).expect("realm");
    let store = meerkat::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
        .expect("SQLite store");
    WorkGraphStore::opt_into_named_audiences(&store)
        .await
        .expect("opt in");
    let graph =
        WorkGraphService::with_scope(Arc::new(store), realm.as_str(), WorkNamespace::default());
    let host = graph
        .clone()
        .with_audience_grant(WorkGraphAudienceGrant::host().assigning([finance()]));
    let goal = make_finance_goal(&host).await;
    let graph = graph
        .with_audience_membership(Arc::new(InFinance(ADMINISTRATOR)))
        .with_attention_ledger_host(
            meerkat::AttentionLedgerHost::new(meerkat::AttentionLedgerOptIn::OptedIn)
                .with_continuity_witness_place(Some(meerkat::AttentionWitnessPlace::in_directory(
                    witness.path(),
                    dir.path(),
                    "reconcile",
                ))),
        );
    let runtime = runtime_with_graph(&dir, &mob_id, graph, true).await;
    let app = runtime.build_reference_app_router(decisions(true));
    let named = json!({"binding_id": goal.attention.binding_id.as_str()});
    let status = "meta/workgraph/goal/status";
    let before = console(&app, Some(ADMINISTRATOR), status, named.clone()).await;
    let row = &before["result"];
    assert_eq!(row["item"]["title"], CONFIDENTIAL_GOAL_TITLE, "{before:#?}");
    assert_eq!(row["attention_weighing"]["record"], "unresolved");
    let answer = console(
        &app,
        Some(ADMINISTRATOR),
        "meta/workgraph/attention/reconcile",
        json!({
            "binding_id": named["binding_id"],
            "expected_revision": row["attention"]["machine_state"]["revision"],
            "item_revision": row["item"]["revision"],
            "starts": 0,
            "reason": "adopt the earlier goal",
        }),
    )
    .await;
    assert_eq!(
        answer["result"]["reconciled"]["record"], "baselined",
        "{answer:#?}"
    );
    let after = console(&app, Some(ADMINISTRATOR), status, named).await;
    let receipts = after["result"]["attention_weighing"]["reconciliations"]
        .as_array()
        .expect("receipts");
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["principal"], ADMINISTRATOR);
    assert_eq!(receipts[0]["reason"], "adopt the earlier goal");
    runtime.shutdown().await;
}

/// A target holds one goal. A signed-in person who makes a goal for a
/// target that a goal of an audience already holds, or moves a binding of
/// their own onto it, is told that the target is occupied. What occupies
/// it is named only to a caller that reads that binding: a member of the
/// goal's audience is told the binding, and a person outside the audience
/// is told neither the binding nor its state.
#[tokio::test(flavor = "multi_thread")]
async fn a_target_a_goal_of_an_audience_holds_is_occupied_for_every_caller_and_named_to_the_audience_alone()
 {
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        let goal = a_goal_confidential_to_finance(&launch).await;
        let binding = goal.attention.binding_id.as_str().to_string();
        let held = json!({ "kind": "session", "session_id": A_SESSION });
        let names_the_occupant = |refusal: &Value| {
            let text = refusal["error"].to_string();
            text.contains(&binding)
                || text.contains(goal.item.id.as_str())
                || text.contains(CONFIDENTIAL_GOAL_TITLE)
                || text.contains("active attention binding")
                || text.contains("paused attention binding")
        };

        // A goal of the person's own for the held target.
        let made = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/goal/create",
            json!({ "title": "another goal for the same session", "target": held }),
        )
        .await;
        assert!(
            made["result"].is_null(),
            "{says:?}: a second goal was made for a held target: {made:#?}"
        );
        assert!(
            made["error"]
                .to_string()
                .contains("occupying attention binding"),
            "{says:?}: the person is told that the target is occupied: {made:#?}"
        );
        assert!(
            !names_the_occupant(&made),
            "{says:?}: a person outside the audience was told what occupies the target: \
             {made:#?}"
        );

        // A binding of the person's own, moved onto the held target.
        let own = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/goal/create",
            json!({
                "title": "a goal of the person's own",
                "target": { "kind": "session", "session_id": ANOTHER_SESSION },
            }),
        )
        .await;
        let own_binding = own["result"]["attention"]["binding_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{says:?}: the person's own goal: {own:#?}"))
            .to_string();
        let moved = console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/attention/reassign",
            json!({
                "binding_id": own_binding,
                "expected_revision": own["result"]["attention"]["machine_state"]["revision"],
                "target": held,
            }),
        )
        .await;
        assert!(
            moved["result"].is_null(),
            "{says:?}: a binding was moved onto a held target: {moved:#?}"
        );
        assert!(
            moved["error"]
                .to_string()
                .contains("occupying attention binding"),
            "{says:?}: the person is told that the target is occupied: {moved:#?}"
        );
        assert!(
            !names_the_occupant(&moved),
            "{says:?}: a person outside the audience was told what occupies the target: \
             {moved:#?}"
        );

        // A member of the goal's audience reads the binding, and is told it.
        if says == Says::AMembershipSource {
            let made = console(
                &launch.app,
                Some(MEMBER),
                "meta/workgraph/goal/create",
                json!({ "title": "another goal for the same session", "target": held }),
            )
            .await;
            assert!(
                made["result"].is_null(),
                "a second goal was made for a held target: {made:#?}"
            );
            assert!(
                made["error"].to_string().contains(&binding),
                "a member of the goal's audience is told the occupying binding: {made:#?}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// A link between an item a caller reads and an item of an audience the
/// caller is not in tells the caller nothing of the other end: the read of
/// the item the caller is given, and the reads of sets, name neither the
/// other item nor its audience, whichever way the link runs.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_to_an_item_outside_the_callers_audience_tells_the_caller_nothing_of_that_item() {
    let launch = launch(Says::AReachSetByHand, true).await;
    let hidden = launch.confidential.id.as_str();
    let open = launch.open.id.as_str();
    // The host links the two items, one link each way, at its own door.
    for link in [
        json!({ "kind": "related", "from_id": open, "to_id": hidden }),
        json!({ "kind": "blocks", "from_id": hidden, "to_id": open }),
    ] {
        let linked = stdin(&launch.runtime, "meta/workgraph/link", link.clone()).await;
        assert!(
            linked["error"].is_null(),
            "the host links {link}: {linked:#?}"
        );
    }
    let as_the_host = stdin(&launch.runtime, "meta/workgraph/snapshot", json!({})).await;
    assert_eq!(
        as_the_host["result"]["edges"].as_array().map(Vec::len),
        Some(2),
        "the row's premise: the host reads both links: {as_the_host:#?}"
    );

    let mut answers = vec![(
        "meta/workgraph/get",
        console(
            &launch.app,
            Some(OUTSIDER),
            "meta/workgraph/get",
            json!({ "id": open }),
        )
        .await,
    )];
    for method in SET_READS {
        answers.push((
            method,
            console(&launch.app, Some(OUTSIDER), method, json!({})).await,
        ));
    }
    for (method, answer) in answers {
        assert!(answer["error"].is_null(), "{method}: {answer:#?}");
        let of_the_item = told_of_the_confidential_item(&answer, &launch);
        assert!(
            of_the_item.is_empty(),
            "{method} told a person outside the audience of the linked item: {of_the_item:?}: \
             {answer:#?}"
        );
    }
    launch.runtime.shutdown().await;
}

/// This door's service holds one namespace, so a read over every namespace
/// is refused whoever asks: a member of an item's audience is answered what
/// a person outside it is answered, and the refusal tells nothing of the
/// item.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_over_every_namespace_tells_a_person_outside_the_audience_nothing_of_the_item() {
    for says in [Says::AMembershipSource, Says::AReachSetByHand] {
        let launch = launch(says, true).await;
        for method in [
            "meta/workgraph/list",
            "meta/workgraph/snapshot",
            "meta/workgraph/events",
        ] {
            let answer = console(
                &launch.app,
                Some(OUTSIDER),
                method,
                json!({ "all_namespaces": true }),
            )
            .await;
            assert!(
                answer["result"].is_null() && !answer["error"].is_null(),
                "{says:?}: {method} over every namespace was answered: {answer:#?}"
            );
            let of_the_item = told_of_the_confidential_item(&answer, &launch);
            assert!(
                of_the_item.is_empty(),
                "{says:?}: {method} over every namespace told a person outside the audience of \
                 the item: {of_the_item:?}: {answer:#?}"
            );
            let to_a_member = console(
                &launch.app,
                Some(MEMBER),
                method,
                json!({ "all_namespaces": true }),
            )
            .await;
            assert_eq!(
                answer["error"], to_a_member["error"],
                "{says:?}: {method} over every namespace is refused the same whoever asks"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// A session no member of the launch holds, other than [`A_SESSION`] and
/// [`ANOTHER_SESSION`].
const A_THIRD_SESSION: &str = "0195c6f2-3b1a-7c4e-8d2f-5a6b7c8d9e11";

/// A reassignment that names no binding answers that no binding has the
/// id, whatever holds the target it names: the binding is looked up before
/// the target is read. So it is for every caller, also on a launch that
/// says nothing of audiences: at the Console, and at the host's own door.
/// A binding the caller reads, moved onto a target another goal holds, is
/// refused as occupied as before, and told what occupies the target.
#[tokio::test(flavor = "multi_thread")]
async fn a_reassignment_that_names_no_binding_answers_not_found_whatever_holds_the_target() {
    let launch = launch(Says::Nothing, true).await;
    // The host makes a goal for a session: that target is held.
    let request: meerkat::GoalCreateRequest = serde_json::from_value(json!({
        "title": "a goal that holds the session",
        "target": { "kind": "session", "session_id": A_SESSION },
    }))
    .expect("a goal request");
    let holder = launch
        .host
        .create_goal(request)
        .await
        .expect("the host's goal");
    let occupant = holder.attention.binding_id.as_str().to_string();
    let names_nothing = a_binding_id_that_names_nothing(&occupant);
    let held = json!({ "kind": "session", "session_id": A_SESSION });
    let free = json!({ "kind": "session", "session_id": ANOTHER_SESSION });

    for method in [
        "meta/workgraph/attention/reassign",
        "meta/workgraph/attention/break_glass_reassign",
    ] {
        let onto = |target: &Value| {
            json!({
                "binding_id": names_nothing,
                "expected_revision": 1,
                "reason": "the session is wedged",
                "target": target,
            })
        };
        let onto_the_held = console(&launch.app, Some(MEMBER), method, onto(&held)).await;
        let onto_a_free = console(&launch.app, Some(MEMBER), method, onto(&free)).await;
        assert!(
            onto_the_held["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("not found")),
            "{method}: a binding id that names nothing, onto a held target: {onto_the_held:#?}"
        );
        assert_eq!(
            refusal_without_its_id(&onto_the_held, &names_nothing),
            refusal_without_its_id(&onto_a_free, &names_nothing),
            "{method}: a binding id that names nothing is answered the same whatever holds the \
             target"
        );
    }
    // The host's own door has the plain reassignment alone.
    let at_the_hosts_door = |target: &Value| json!({ "binding_id": names_nothing, "expected_revision": 1, "target": target });
    let onto_the_held = stdin(
        &launch.runtime,
        "meta/workgraph/attention/reassign",
        at_the_hosts_door(&held),
    )
    .await;
    let onto_a_free = stdin(
        &launch.runtime,
        "meta/workgraph/attention/reassign",
        at_the_hosts_door(&free),
    )
    .await;
    assert!(
        onto_the_held["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("not found")),
        "the host's own door, a binding id that names nothing, onto a held target: \
         {onto_the_held:#?}"
    );
    assert_eq!(
        refusal_without_its_id(&onto_the_held, &names_nothing),
        refusal_without_its_id(&onto_a_free, &names_nothing),
        "the host's own door answers a binding id that names nothing the same whatever holds \
         the target"
    );

    // A binding the caller reads, moved onto the held target: occupied, and
    // told by what.
    let own = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/goal/create",
        json!({
            "title": "a goal of the person's own",
            "target": { "kind": "session", "session_id": A_THIRD_SESSION },
        }),
    )
    .await;
    let own_binding = own["result"]["attention"]["binding_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the person's own goal: {own:#?}"))
        .to_string();
    let moved = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/attention/reassign",
        json!({
            "binding_id": own_binding,
            "expected_revision": own["result"]["attention"]["machine_state"]["revision"],
            "target": held,
        }),
    )
    .await;
    assert!(
        moved["result"].is_null(),
        "a binding was moved onto a held target: {moved:#?}"
    );
    let told = moved["error"].to_string();
    assert!(
        told.contains("already has an active attention binding") && told.contains(&occupant),
        "a binding the caller reads, moved onto a held target, is refused as occupied and told \
         what occupies it: {moved:#?}"
    );
    launch.runtime.shutdown().await;
}

/// The targets the goals of the row below are made for. For the first
/// nothing says who made the goal: a session no member holds. For the other
/// three the maker of a goal can be told from its target: another person's
/// key, the maker's own key, and a member of the launch's mob.
fn targets_a_goal_is_made_for() -> Vec<(&'static str, Value)> {
    vec![
        (
            "a session no member holds",
            json!({ "kind": "session", "session_id": A_SESSION }),
        ),
        (
            "another person",
            json!({
                "kind": "owner",
                "owner_key": { "kind": "principal", "id": "carol@example.test" },
            }),
        ),
        (
            "the person who makes it",
            json!({ "kind": "owner", "owner_key": { "kind": "principal", "id": MEMBER } }),
        ),
        (
            "a member of the mob",
            json!({ "kind": "identity", "identity": "lead-one" }),
        ),
    ]
}

/// A goal a signed-in person makes at the Console is made by a bound caller
/// where the launch says something of audiences, and by nobody the value
/// names where it says nothing. Where the host did not opt in to starting
/// attention turns a caller reads no difference: the goal's status answers
/// what the attention ledger and the host's switch say of the binding
/// exactly as on a launch that says nothing of audiences, whoever the goal
/// is made for.
#[tokio::test(flavor = "multi_thread")]
async fn the_status_of_a_goal_made_at_the_console_is_the_same_on_every_launch_whose_host_did_not_opt_in()
 {
    const SAID_OF_THE_BINDING: [&str; 4] = [
        "attention_weighing",
        "attention_turn_starts",
        "attention_continuity",
        "attention_start_pass",
    ];
    let mut answered = Vec::new();
    for says in [
        Says::Nothing,
        Says::AReachSetByHand,
        Says::AMembershipSource,
    ] {
        let launch = launch(says, true).await;
        let mut said_of = Vec::new();
        for (what, target) in targets_a_goal_is_made_for() {
            let created = console(
                &launch.app,
                Some(MEMBER),
                "meta/workgraph/goal/create",
                json!({ "title": format!("a goal made at the Console for {what}"), "target": target }),
            )
            .await;
            let binding = created["result"]["attention"]["binding_id"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("{says:?}: the goal the person made for {what}: {created:#?}")
                })
                .to_string();
            let status = console(
                &launch.app,
                Some(MEMBER),
                "meta/workgraph/goal/status",
                json!({ "binding_id": binding }),
            )
            .await;
            assert!(status["error"].is_null(), "{says:?}, {what}: {status:#?}");
            let said: Vec<Value> = SAID_OF_THE_BINDING
                .iter()
                .map(|member| status["result"][member].clone())
                .collect();
            eprintln!(
                "{says:?}: goal/status says of the binding of a goal made for {what}: {said:?}"
            );
            said_of.push((what, said));
        }
        answered.push((says, said_of));
        launch.runtime.shutdown().await;
    }
    let (_, as_before) = answered[0].clone();
    for (what, said) in &as_before {
        assert_ne!(
            said[1],
            json!("opted_in"),
            "the row's premise, for a goal made for {what}: the host of these launches did not \
             opt in to attention turns"
        );
    }
    for (says, said_of) in answered {
        assert_eq!(
            said_of, as_before,
            "{says:?}: the status of a goal made at the Console differs from the one on a \
             launch that says nothing of audiences"
        );
    }
}

/// A session no member of the launch holds, other than the three above: the
/// target of the goal with no audience that the prune rows end.
const A_FOURTH_SESSION: &str = "0195c6f2-3b1a-7c4e-8d2f-5a6b7c8d9e12";

/// The launches whose WorkGraph value says something of audiences.
const SAYS_SOMETHING: [Says; 4] = [
    Says::AMembershipSource,
    Says::AReachSetByHand,
    Says::AGrantThatNamesNoAudience,
    Says::ASourceThatCannotBeRead,
];

/// Two goals the host made and ended through its own value, one
/// confidential to `finance` and one with no audience. Each goal's binding
/// is stopped, and a prune deletes the stopped bindings of the launch's
/// graph. Answers the two binding ids, the confidential goal's first.
async fn two_goals_the_host_ended(launch: &Launch) -> [String; 2] {
    let confidential = a_goal_confidential_to_finance(launch).await;
    let open: meerkat::GoalCreateRequest = serde_json::from_value(json!({
        "title": "a goal with no audience",
        "target": { "kind": "session", "session_id": A_FOURTH_SESSION },
    }))
    .expect("a goal request");
    let open = launch
        .host
        .create_goal(open)
        .await
        .expect("the host's goal");
    let bindings = [
        confidential.attention.binding_id.as_str().to_string(),
        open.attention.binding_id.as_str().to_string(),
    ];
    for binding in &bindings {
        let as_the_host_reads_it = the_goal_as_the_host_reads_it(launch, binding).await;
        let close: meerkat::GoalRequestCloseRequest = serde_json::from_value(json!({
            "binding_id": binding,
            "expected_revision": as_the_host_reads_it["item"]["revision"],
        }))
        .expect("a close request");
        let closed = launch
            .host
            .goal_request_close(close)
            .await
            .expect("the host ends its goal");
        assert!(
            matches!(
                closed.attention.status,
                meerkat::WorkAttentionStatus::Stopped
            ),
            "the rows' premise: a goal the host ended leaves a stopped binding: {:?}",
            closed.attention.status
        );
    }
    bindings
}

/// Whether the host still reads the binding `binding` through its own
/// value. A pruned binding is read by nobody.
async fn the_host_still_reads(launch: &Launch, binding: &str) -> bool {
    let request: meerkat::GoalStatusRequest =
        serde_json::from_value(json!({ "binding_id": binding })).expect("a status request");
    match launch.host.goal_status(request).await {
        Ok(_) => true,
        Err(WorkGraphError::AttentionNotFound { .. }) => false,
        Err(other) => panic!("the host's read of the binding {binding} failed: {other:?}"),
    }
}

async fn offers_prune(launch: &Launch, caller: Option<&str>) -> bool {
    let answer = console(&launch.app, caller, "meta/capabilities", json!({})).await;
    assert!(answer["error"].is_null(), "{answer:#?}");
    let methods = answer["result"]["methods"].as_array().expect("method list");
    assert!(
        methods.iter().any(|m| m == "meta/workgraph/create"),
        "these callers can otherwise manage work items"
    );
    methods
        .iter()
        .any(|m| m == "meta/workgraph/attention/prune")
}

/// The prune of `caller` at the launch's Console is refused as the
/// reconciliation of an attention record is refused that caller, and it
/// deletes nothing: the host still reads both `bindings`.
async fn the_prune_is_refused_as_the_reconciliation_is(
    launch: &Launch,
    says: Says,
    caller: Option<&str>,
    bindings: &[String; 2],
) {
    let who = caller.unwrap_or("a caller with no sign-in");
    assert!(
        !offers_prune(launch, caller).await,
        "{says:?}: prune advertised to {who}"
    );
    // The model of the refusal: the reconciliation, which a caller who is
    // no access administrator is refused before any binding is read.
    let model = console(
        &launch.app,
        caller,
        "meta/workgraph/attention/reconcile",
        json!({
            "binding_id": a_binding_id_that_names_nothing(&bindings[0]),
            "expected_revision": 1,
            "item_revision": 1,
            "starts": 0,
            "reason": "the record is behind",
        }),
    )
    .await;
    assert_eq!(
        model["error"]["data"]["kind"],
        json!("access_denied"),
        "{says:?}: the row's premise: {who} is refused the reconciliation: {model:#?}"
    );
    let pruned = console(
        &launch.app,
        caller,
        "meta/workgraph/attention/prune",
        json!({}),
    )
    .await;
    assert!(
        pruned["result"].is_null(),
        "{says:?}: the prune of {who}, who is no access administrator, was carried out: \
         {pruned:#?}"
    );
    assert_eq!(
        (&pruned["error"]["code"], &pruned["error"]["data"]),
        (&model["error"]["code"], &model["error"]["data"]),
        "{says:?}: the prune of {who} is refused as the reconciliation is: {pruned:#?}"
    );
    for binding in bindings {
        assert!(
            the_host_still_reads(launch, binding).await,
            "{says:?}: the refused prune of {who} deleted the binding {binding}"
        );
    }
}

/// On a launch whose value says something of audiences the prune of ended
/// attention bindings at the Console is an access administrator's alone, as
/// the reconciliation of an attention record is. A prune deletes every
/// stopped and superseded binding of the launch's graph up to a bound of
/// time, whatever audience its goal belongs to, and a caller of such a
/// launch is given only what the host's audiences give it. So a signed-in
/// person who holds the manage grant and is no administrator is refused the
/// prune there, a member of the goal's audience as a person outside it. At
/// a Console that has no access configuration nobody is an administrator,
/// and a caller with no sign-in is refused there. The refusal is the one
/// the reconciliation answers that caller, and nothing is deleted. The two
/// refusals are compared in their code and their whole `data`: where the
/// host's membership source cannot be read, the prune's refusal says of
/// its caller what every refusal of the door says there.
#[tokio::test(flavor = "multi_thread")]
async fn a_prune_on_a_launch_with_audiences_is_refused_to_a_caller_who_is_no_access_administrator()
{
    for says in SAYS_SOMETHING {
        let signed_in = launch(says, true).await;
        let bindings = two_goals_the_host_ended(&signed_in).await;
        for person in [OUTSIDER, MEMBER] {
            the_prune_is_refused_as_the_reconciliation_is(
                &signed_in,
                says,
                Some(person),
                &bindings,
            )
            .await;
        }
        signed_in.runtime.shutdown().await;

        // A Console that asks for no sign-in and has no access
        // configuration.
        let open = launch(says, false).await;
        let bindings = two_goals_the_host_ended(&open).await;
        the_prune_is_refused_as_the_reconciliation_is(&open, says, None, &bindings).await;
        open.runtime.shutdown().await;
    }
}

/// An access administrator's prune is carried out on a launch whose value
/// says something of audiences: it deletes the ended bindings of the
/// launch's graph, the binding of a goal of an audience the host puts the
/// administrator in none of included.
#[tokio::test(flavor = "multi_thread")]
async fn an_access_administrator_prunes_on_a_launch_with_audiences() {
    for says in SAYS_SOMETHING {
        let launch = launch(says, true).await;
        let bindings = two_goals_the_host_ended(&launch).await;
        assert!(offers_prune(&launch, Some(ADMINISTRATOR)).await, "{says:?}");
        let pruned = console(
            &launch.app,
            Some(ADMINISTRATOR),
            "meta/workgraph/attention/prune",
            json!({}),
        )
        .await;
        assert_eq!(
            pruned["result"]["pruned"],
            json!(2),
            "{says:?}: an administrator's prune deletes the two ended bindings: {pruned:#?}"
        );
        for binding in &bindings {
            assert!(
                !the_host_still_reads(&launch, binding).await,
                "{says:?}: the administrator's prune left the binding {binding}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// On a launch whose value says nothing of audiences a prune is carried out
/// as it always was: for a signed-in person who holds the manage grant and
/// is no administrator, and for a caller with no sign-in at a Console that
/// has no access configuration.
#[tokio::test(flavor = "multi_thread")]
async fn a_prune_on_a_launch_that_says_nothing_of_audiences_is_carried_out_as_before() {
    for (require_app_auth, caller) in [(true, Some(OUTSIDER)), (false, None)] {
        let launch = launch(Says::Nothing, require_app_auth).await;
        let bindings = two_goals_the_host_ended(&launch).await;
        assert!(offers_prune(&launch, caller).await, "{caller:?}");
        let pruned = console(
            &launch.app,
            caller,
            "meta/workgraph/attention/prune",
            json!({}),
        )
        .await;
        assert_eq!(
            pruned["result"]["pruned"],
            json!(2),
            "{caller:?}: the prune deletes the two ended bindings: {pruned:#?}"
        );
        for binding in &bindings {
            assert!(
                !the_host_still_reads(&launch, binding).await,
                "{caller:?}: the prune left the binding {binding}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

/// The host's own stdin door authenticates nobody and is no Console
/// caller: its prune is carried out whatever the launch's value says of
/// audiences. The reconciliation is no method of that door on any launch:
/// it records the Console principal who reconciled, and the stdin door has
/// none to record, so a call of it there answers that the method was not
/// found.
#[tokio::test(flavor = "multi_thread")]
async fn the_hosts_stdin_door_prunes_whatever_the_launch_says_of_audiences() {
    for says in [
        Says::Nothing,
        Says::AMembershipSource,
        Says::AReachSetByHand,
        Says::AGrantThatNamesNoAudience,
        Says::ASourceThatCannotBeRead,
    ] {
        let launch = launch(says, true).await;
        let bindings = two_goals_the_host_ended(&launch).await;
        let reconciled = stdin(
            &launch.runtime,
            "meta/workgraph/attention/reconcile",
            json!({
                "binding_id": bindings[0],
                "expected_revision": 1,
                "item_revision": 1,
                "starts": 0,
                "reason": "the record is behind",
            }),
        )
        .await;
        assert_eq!(
            reconciled["error"]["code"],
            json!(-32601),
            "{says:?}: the reconciliation is no method of the stdin door: {reconciled:#?}"
        );
        let pruned = stdin(&launch.runtime, "meta/workgraph/attention/prune", json!({})).await;
        assert_eq!(
            pruned["result"]["pruned"],
            json!(2),
            "{says:?}: the stdin door's prune deletes the two ended bindings: {pruned:#?}"
        );
        for binding in &bindings {
            assert!(
                !the_host_still_reads(&launch, binding).await,
                "{says:?}: the stdin door's prune left the binding {binding}"
            );
        }
        launch.runtime.shutdown().await;
    }
}

#[tokio::test]
async fn operational_rows_and_dispositions_follow_the_same_scoped_item_visibility() {
    let launch = launch(Says::AMembershipSource, true).await;
    let public = &launch.open;
    let private = &launch.confidential;
    let snapshot = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/snapshot",
        json!({}),
    )
    .await;
    assert_eq!(snapshot["result"]["operational"], true, "{snapshot}");
    assert_eq!(snapshot["result"]["supports_disposition"], true);
    assert!(!snapshot.to_string().contains(private.id.as_str()));
    let row = &snapshot["result"]["items"][0]["operational"];
    assert_eq!(row["work_ref"]["item_id"], json!(public.id));
    assert_eq!(row["revision"], public.revision);
    assert_eq!(row["state"], "ready");
    assert!(row.get("running").is_none());

    let body = |id: &str| {
        json!({
            "key":"reviewed-set-1",
            "action":"cancel",
            "items":[{"id":public.id,"expected_revision":public.revision},{"id":id,"expected_revision":private.revision}],
            "reason":"Both checks have been replaced"
        })
    };
    let method = "meta/workgraph/dispose";
    let hidden = console(
        &launch.app,
        Some(OUTSIDER),
        method,
        body(private.id.as_str()),
    )
    .await;
    let missing = console(&launch.app, Some(OUTSIDER), method, body(NAMES_NOTHING)).await;
    assert_eq!(
        refusal_without_its_id(&hidden, private.id.as_str()),
        refusal_without_its_id(&missing, NAMES_NOTHING)
    );
    assert_eq!(
        launch
            .host
            .get(None, None, public.id.clone())
            .await
            .unwrap()
            .revision,
        public.revision
    );

    let mut forged = body(private.id.as_str());
    forged["actor"] = json!({"kind":"principal","id":MEMBER});
    let refused = console(&launch.app, Some(MEMBER), method, forged).await;
    assert!(refused.get("error").is_some(), "{refused}");
    let done = console(&launch.app, Some(MEMBER), method, body(private.id.as_str())).await;
    assert_eq!(done["result"]["actor"]["id"], MEMBER, "{done}");
    assert_eq!(done["result"]["items"].as_array().unwrap().len(), 2);
    let replay = console(&launch.app, Some(MEMBER), method, body(private.id.as_str())).await;
    assert_eq!(replay["result"], done["result"]);
    let after = console(
        &launch.app,
        Some(OUTSIDER),
        method,
        body(private.id.as_str()),
    )
    .await;
    assert!(after["result"].is_null());
}

/// The group survives a fresh read, even though its retained item and its
/// superseded source now belong to different snapshot windows. A reader of
/// both items still cannot see another person's private disposition.
#[tokio::test]
async fn operational_history_belongs_to_one_operator_and_spans_visible_windows() {
    let launch = launch(Says::AMembershipSource, true).await;
    let source = &launch.confidential;
    let kept = &launch.open;
    let key = "retain-public-followup";
    let reason = "The old entry is covered by the retained review";
    let command = json!({
        "key":key, "action":"supersede", "reason":reason,
        "items":[{"id":source.id,"expected_revision":source.revision}],
        "retained":{"id":kept.id,"expected_revision":kept.revision}
    });
    let write = console(&launch.app, Some(MEMBER), "meta/workgraph/dispose", command).await;
    assert_eq!(write["result"]["key"], key, "{write}");
    let read = "meta/workgraph/snapshot";
    for (params, expected) in [
        (json!({}), &kept.id),
        (
            json!({"include_terminal":true,"statuses":["cancelled"]}),
            &source.id,
        ),
    ] {
        let response = console(&launch.app, Some(MEMBER), read, params).await;
        let row = &response["result"]["items"][0];
        assert_eq!(row["id"], json!(expected), "{response}");
        assert_eq!(
            row["operational"]["dispositions"],
            json!([write["result"]]),
            "{response}"
        );
    }
    let public = console(&launch.app, Some(OUTSIDER), read, json!({})).await;
    assert_eq!(public["result"]["items"][0]["id"], json!(kept.id));
    assert!(!public.to_string().contains(source.id.as_str()));
    let shared = console(
        &shared_console(&launch),
        Some(MEMBER),
        read,
        at_the_shared_console(json!({})),
    )
    .await;
    let host = stdin(&launch.runtime, read, json!({})).await;
    for answer in [public, shared, host] {
        assert!(answer["result"]["items"].is_array(), "{answer}");
        for forbidden in [reason, key, "dispositions"] {
            assert!(!answer.to_string().contains(forbidden), "{answer}");
        }
    }
}

/// Losing access to just one pin hides the entire receipt, including its
/// key and free text, from the person who originally committed the group.
#[tokio::test]
async fn operational_history_rechecks_every_pin_under_the_readers_current_grant() {
    let launch = launch(Says::AMembershipSource, true).await;
    let public = &launch.open;
    let private = &launch.confidential;
    let pin = |item: &WorkItem| meerkat::WorkDispositionPin::new(item.id.clone(), item.revision);
    let before = launch
        .host
        .clone()
        .with_commit_origin(meerkat::WorkGraphCommitOrigin::Operator {
            principal: OUTSIDER.into(),
        })
        .for_caller(WorkOwnerKey::principal(OUTSIDER).unwrap())
        .await
        .unwrap()
        .with_audience_grant(WorkGraphAudienceGrant::member_of([finance()]));
    before
        .dispose_group(meerkat::WorkDispositionRequest::new(
            meerkat::WorkAdmissionKey::new("only-when-given").unwrap(),
            meerkat::WorkDispositionAction::Consolidate,
            vec![pin(public)],
            Some(pin(private)),
            "Personal note".into(),
        ))
        .await
        .unwrap();
    assert_eq!(before.recent_dispositions(None).await.unwrap().len(), 1);
    let answer = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/snapshot",
        json!({}),
    )
    .await;
    assert_eq!(answer["result"]["items"][0]["id"], json!(public.id));
    for forbidden in [
        private.id.as_str(),
        "Personal note",
        "only-when-given",
        "dispositions",
    ] {
        assert!(!answer.to_string().contains(forbidden), "{answer}");
    }
    // Seeing both items does not give the other operator's receipt.
    let member = console(
        &launch.app,
        Some(MEMBER),
        "meta/workgraph/snapshot",
        json!({}),
    )
    .await;
    assert_eq!(member["result"]["items"].as_array().unwrap().len(), 2);
    assert!(!member.to_string().contains("dispositions"));
}

#[tokio::test]
async fn operational_wait_note_is_checked_saved_and_scoped_to_the_readable_item() {
    let launch = launch(Says::AMembershipSource, true).await;
    let item = &launch.open;
    let note =
        json!({"reason":"Need the corrected input","resume_when":"After reviewer verification"});
    let body = |id: &str, rev: u64, value: Value| json!({"id":id,"expected_revision":rev,"wait_note":{"op":"set","value":value},"snoozed_until":"2099-01-01T00:00:00Z"});
    let method = "meta/workgraph/update";
    for params in [
        body(
            launch.confidential.id.as_str(),
            launch.confidential.revision,
            note.clone(),
        ),
        body(
            item.id.as_str(),
            item.revision,
            json!({"reason":"  ","resume_when":"review"}),
        ),
        body(item.id.as_str(), item.revision, json!({"reason":"waiting"})),
    ] {
        let failed = console(&launch.app, Some(OUTSIDER), method, params).await;
        assert!(failed.get("error").is_some(), "{failed}");
    }
    let params = body(item.id.as_str(), item.revision, note.clone());
    let answer = console(&launch.app, Some(OUTSIDER), method, params.clone()).await;
    assert_eq!(answer["result"]["item"]["wait_note"], note, "{answer}");
    let stale = console(&launch.app, Some(OUTSIDER), method, params).await;
    assert!(stale.get("error").is_some(), "{stale}");
    let page = console(
        &launch.app,
        Some(OUTSIDER),
        "meta/workgraph/snapshot",
        json!({}),
    )
    .await;
    assert_eq!(page["result"]["supports_wait_note"], true);
    let row = &page["result"]["items"][0];
    assert_eq!(row["wait_note"], note);
    assert_eq!(row["operational"]["state"], "deferred", "{page}");
    assert_eq!(row["revision"], item.revision + 1);
    assert!(!page.to_string().contains(launch.confidential.id.as_str()));
    launch.runtime.shutdown().await;
}
