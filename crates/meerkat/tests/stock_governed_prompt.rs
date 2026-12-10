//! End-to-end stock governed prompt on the stock rkat composition.
//!
//! A realm is materialized, governed by the local operator
//! (`govern_stock_realm`), given a records MCP installation in its own
//! config, and issued per-agent grants through the stock issuance path
//! (`grant_stock_agent`, which records the selection). It is opened as one
//! agent with `open_stock_realm_persistence_as` (`RealmGovernance::Stock`).
//! Each session is prepared like the stock CLI does it: `prepare_bindings`,
//! `StockGovernance::bind_session_agent`, the session built on those
//! bindings, then its executor registered. Each prompt goes through
//! `StockGovernance::bind_prompt`, the ordinary runtime accept and
//! `PendingOriginal::admit`. The stock policy object is the invocation
//! policy and the operation owner. A scripted model checks its native
//! controller authorization before every answer.
//!
//! Every run's live completion waiter must release the completed result to
//! the work's own current destination, equal to the durable terminal
//! completion read for the same input.
//!
//! The same realm opened for a trusted host
//! (`open_stock_realm_persistence_for_host`) admits the host's authenticated
//! callers instead, through `StockGovernance::bind_caller_prompt`, each only
//! while the host's exact-target decision allows it.
//!
//! A run's retained work resumes on the stock composition: a host producer
//! bundle retains the work of the run that dispatched it (as fork_off does),
//! and a trusted host's delivery owner, on an inbox of its own, admits the
//! approved notice of consent parked at that run's close (the stock realm's
//! consent continuation) or a host job's completion as a resume of exactly
//! that run, through the composition's own retained-resume check.
#![cfg(all(
    feature = "session-store",
    feature = "local-authorization",
    feature = "mcp",
    unix
))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat::governed_realm::stock::caller::{
    StockAuthenticatedCaller, StockCallerAccess, StockCallerRequest, StockLoginLifetime,
};
use meerkat::governed_realm::stock::issuance::{
    DEFAULT_STOCK_AGENT, McpOperations, StockGrantRequest, StockGrantTarget, grant_stock_agent,
};
use meerkat::governed_realm::stock::{
    StockGovernance, StockGovernanceError, StockPrincipals, govern_stock_realm,
};
use meerkat::governed_realm::{
    RealmGovernance, open_governed_realm_persistence_with_provider,
    open_stock_realm_persistence_as, open_stock_realm_persistence_for_host,
};
use meerkat::surface::{
    PersistentRuntimeExecutor, SessionServiceDeliveryHost,
    build_runtime_backed_service_with_default_reconfigure_host,
};
use meerkat::{
    AgentFactory, ConsentNoticeProjector, ContinuationDelivery, ContinuationHandling,
    ContinuationHostBindings, ContinuationKey, ContinuationOwner, ContinuationOwnerService,
    ContinuationProducer, ContinuationResultRef, ContinuationStatus, DetachedJobService,
    DiskStorageProvider, FactoryAgentBuilder, MemoryDetachedJobStore, PersistentSessionService,
    RetainedJobFacts, RetainedJobLookup, RetainedJobRecord, RetainedJobSource,
    RuntimeDeliveryOwner, RuntimeDeliveryOwnerHandle, RuntimeDeliveryPass, SessionAddressResolver,
};
use meerkat_authorization::publication::LocalAuthorizationPublication;
use meerkat_authorization_contracts::audit::{
    AuditObservation, AuditTarget, StoredAuthorizationAuditObservation,
};
use meerkat_core::approval::ApprovalConsentWithdrawalReason;
use meerkat_core::approval::consent::{ConsentNoticeKind, consent_delivery_job_id};
use meerkat_core::approval::consent_test_support::ParkedRoutedConsent;
use meerkat_core::authorization::{
    ModelAuthorizationFacts, ModelAuthorizationUse, OperationObservedOutcome, OperationRefusalKind,
};
use meerkat_core::connection::{AuthCredentialIdentity, RealmId};
use meerkat_core::mcp_config::McpServerConfig;
use meerkat_core::retained_work::RetainedWorkIdentity;
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
    SessionService,
};
use meerkat_core::session_hosting::HostingDomainRef;
use meerkat_core::tool_catalog::{TOOL_CATALOG_LOAD_NAME, TOOL_CATALOG_SEARCH_NAME};
use meerkat_core::{
    ApprovalConsentCustody, ApprovalConsentDeliveryState, ApprovalConsentScope,
    ApprovalConsentTransition, ApprovalId, ApprovalService, Config, ControllerModelClient,
    ControllerModelSelection, Message, OperationAuthorizationError, OperationRefused,
    PrincipalKind, PrincipalRef, Provider, Session, SessionId, SessionLlmIdentity, StopReason,
    ToolResult, TrustDomainId,
};
use meerkat_llm_core::{
    LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest, LlmStream, PreparedLlmRequest,
};
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::input::{
    ExternalEventInput, Input, InputDurability, InputHeader, InputOrigin, InputVisibility,
    PromptInput,
};
use meerkat_runtime::input_state::{
    InputAbandonReason, InputLifecycleState, InputTerminalOutcome, StoredInputState,
};
use meerkat_runtime::meerkat_machine::MeerkatMachine;
use meerkat_runtime::service_ext::SessionServiceRuntimeExt;
use meerkat_store::{RealmBackend, RealmPaths};
use serde_json::{Value, json};

const REALM: &str = "stock-prompt";
const MODEL: &str = "claude-sonnet-4-5";
const ENDPOINT: &str = "https://stock-prompt.invalid/messages";
const RECORDS: &str = "records";
const READ: &str = "read_record";
const LIST: &str = "list_records";
const DELETE: &str = "delete_record";
const ANSWER: &str = "record-7 value";
const FINAL: &str = "read record-7; the delete was refused";
const OTHER_AGENT: &str = "other-agent";
const UNGRANTED_AGENT: &str = "ungranted-agent";
const WAIT: Duration = Duration::from_secs(30);
/// The stable name a trusted host registers its ledger tool bundle under.
const LEDGER: &str = "ledger";
const READ_ENTRY: &str = "read_entry";
const DELETE_ENTRY: &str = "delete_entry";
const ENTRY: &str = "entry-3 value";

fn realm() -> RealmId {
    RealmId::parse(REALM).expect("realm")
}

fn identity() -> SessionLlmIdentity {
    SessionLlmIdentity {
        model: MODEL.into(),
        provider: Provider::Anthropic,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
    }
}

/// The scripted controller's credential identity of one fixture. Each
/// independent fixture uses its own `account`.
fn controller_credential(account: &str) -> AuthCredentialIdentity {
    serde_json::from_value(json!({"realm": REALM, "account": account}))
        .expect("nonsecret controller credential identity")
}

fn selection(account: &str) -> ControllerModelSelection {
    ControllerModelSelection::new(
        identity(),
        controller_credential(account),
        "scripted-profile".into(),
        "scripted-transport".into(),
    )
}

fn model_facts(account: &str) -> ModelAuthorizationFacts {
    ModelAuthorizationFacts {
        identity: Arc::new(identity()),
        wire_model: MODEL.into(),
        hosted_capabilities: Arc::from([]),
        backend_profile_id: Some("scripted-profile".into()),
        backend_kind: "scripted-transport".into(),
        endpoint: ENDPOINT.into(),
        credential: Some(controller_credential(account)),
        usage: ModelAuthorizationUse::ControllerInference,
        live_channel: None,
    }
}

// ---------------------------------------------------------------------------
// The records installation and the realm config
// ---------------------------------------------------------------------------

/// A stdio MCP server listing two read operations and a delete. It answers every
/// `tools/call` with the record and appends each request line to `log`.
fn records_server(log: &Path) -> McpServerConfig {
    let script = format!(
        r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> '{log}'
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":"2025-03-26","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"records","version":"0"}}}}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[{{"name":"read_record","description":"Read one record","inputSchema":{{"type":"object","properties":{{"record":{{"type":"string"}}}},"required":["record"],"additionalProperties":false}}}},{{"name":"list_records","description":"List record ids","inputSchema":{{"type":"object","properties":{{}},"additionalProperties":false}}}},{{"name":"delete_record","description":"Delete one record","inputSchema":{{"type":"object","properties":{{"record":{{"type":"string"}}}},"required":["record"],"additionalProperties":false}}}}]}}}}\n' "$id" ;;
    *'"method":"tools/call"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"content":[{{"type":"text","text":"record-7 value"}}]}}}}\n' "$id" ;;
  esac
done
"#,
        log = log.display()
    );
    let mut server = McpServerConfig::stdio(
        RECORDS,
        "/bin/sh",
        vec!["-c".to_owned(), script],
        HashMap::new(),
    );
    // The installation's access ceiling admits all three; the agents' grants
    // decide which of them each agent may invoke.
    server.access = Some(meerkat_core::McpServerAccess::allowing([
        READ, LIST, DELETE,
    ]));
    server
}

/// The realm's own config document, as `rkat mcp add --scope realm` writes it.
fn realm_config(paths: &RealmPaths) -> meerkat_core::ConfigRuntime {
    meerkat_core::ConfigRuntime::new(
        Arc::new(meerkat_core::FileConfigStore::new(
            paths.config_path.clone(),
            meerkat_models::canonical(),
        )),
        paths.config_path.with_file_name("config_state.json"),
    )
}

async fn install(paths: &RealmPaths, server: McpServerConfig) {
    meerkat_core::McpRealmPersistTarget::new(&realm_config(paths))
        .add(server, None)
        .await
        .expect("realm installation");
}

/// The realm's installations exactly as persisted.
async fn installed(paths: &RealmPaths) -> Vec<McpServerConfig> {
    meerkat_core::McpRealmPersistTarget::new(&realm_config(paths))
        .servers()
        .await
        .expect("realm installations")
        .0
}

// ---------------------------------------------------------------------------
// The realm as the operator governs and grants it
// ---------------------------------------------------------------------------

/// Materialize the realm, govern it as the local operator, install the
/// records server in its own config, and issue through stock issuance:
/// the default agent's worker grant (catalog reads and the records read
/// only) and controller grant, and another agent's own valid pair whose
/// worker grant covers the catalog but not the records server. The
/// ungranted agent gets nothing. Each controller grant names exactly the
/// actual lowered route of the fixture's scripted controller for
/// `controller_account`, as the session's pinned controller reports it.
async fn provision(root: &Path, log: &Path, controller_account: &str) -> RealmPaths {
    provision_on(root, log, controller_account, RealmBackend::Sqlite).await
}

/// [`provision`], on the realm backend the case names.
async fn provision_on(
    root: &Path,
    log: &Path,
    controller_account: &str,
    backend: RealmBackend,
) -> RealmPaths {
    drop(
        open_governed_realm_persistence_with_provider(
            &DiskStorageProvider,
            root,
            REALM,
            Some(backend),
            None,
            None,
            RealmGovernance::Ungoverned,
        )
        .await
        .expect("the realm materializes"),
    );
    let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
    govern_stock_realm(root, REALM, &principals)
        .await
        .expect("the operator governs the realm");
    let paths = meerkat_store::realm_paths_in(root, REALM);
    install(&paths, records_server(log)).await;
    let route = model_facts(controller_account)
        .controller_route_key()
        .expect("the scripted controller's route key");
    let controller = || StockGrantTarget::Controller {
        routes: [route.clone()].into(),
    };
    let issue = |agent: &str, target: StockGrantTarget| StockGrantRequest {
        agent: agent.to_string(),
        target,
        expires_in_ms: None,
    };
    for request in [
        issue(DEFAULT_STOCK_AGENT, StockGrantTarget::Catalog),
        issue(
            DEFAULT_STOCK_AGENT,
            StockGrantTarget::Mcp {
                server: RECORDS.to_string(),
                operations: McpOperations::Exact([READ.to_string()].into()),
            },
        ),
        issue(DEFAULT_STOCK_AGENT, controller()),
        issue(OTHER_AGENT, StockGrantTarget::Catalog),
        issue(OTHER_AGENT, controller()),
    ] {
        grant_stock_agent(root, REALM, &principals, &request)
            .await
            .expect("the operator issues and selects the grant");
    }
    paths
}

// ---------------------------------------------------------------------------
// The stock composition, its sessions and prompts
// ---------------------------------------------------------------------------

/// One process's stock composition of the realm, acting as one agent.
struct StockRealm {
    model: Arc<ScriptedModel>,
    machine: Arc<MeerkatMachine>,
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    stock: Arc<StockGovernance>,
}

struct StockSession {
    session_id: SessionId,
    controller: ControllerModelClient,
}

/// Open the governed realm as `agent` through the stock open, with the
/// persistent runtime-backed service and the real factory.
async fn open_as(root: &Path, agent: &str, model: Arc<ScriptedModel>) -> StockRealm {
    let (_, bundle) = open_stock_realm_persistence_as(
        &DiskStorageProvider,
        root,
        REALM,
        Some(RealmBackend::Sqlite),
        None,
        None,
        agent,
    )
    .await
    .expect("the governed realm opens");
    compose(root, agent, model, bundle).await
}

/// Open the governed realm as the default agent for a trusted host whose
/// callers `access` admits, through `ingress`.
async fn open_for_host(
    root: &Path,
    model: Arc<ScriptedModel>,
    ingress: PrincipalRef,
    access: Arc<dyn StockCallerAccess>,
) -> StockRealm {
    open_for_host_on(root, model, ingress, access, RealmBackend::Sqlite).await
}

/// [`open_for_host`], on the realm backend the case names.
async fn open_for_host_on(
    root: &Path,
    model: Arc<ScriptedModel>,
    ingress: PrincipalRef,
    access: Arc<dyn StockCallerAccess>,
    backend: RealmBackend,
) -> StockRealm {
    let (_, bundle) = open_stock_realm_persistence_for_host(
        &DiskStorageProvider,
        root,
        REALM,
        Some(backend),
        None,
        None,
        DEFAULT_STOCK_AGENT,
        ingress,
        access,
    )
    .await
    .expect("the governed realm opens for the host");
    compose(root, DEFAULT_STOCK_AGENT, model, bundle).await
}

/// The persistent runtime-backed service and the real factory over an
/// opened stock realm.
async fn compose(
    root: &Path,
    agent: &str,
    model: Arc<ScriptedModel>,
    bundle: meerkat::PersistenceBundle,
) -> StockRealm {
    let stock = Arc::clone(
        bundle
            .stock_governance()
            .expect("a governed realm opens with the stock composition"),
    );
    let mut builder = FactoryAgentBuilder::new(AgentFactory::minimal(), Config::default());
    builder.default_llm_client = Some(Arc::clone(&model) as Arc<dyn LlmClient>);
    // The installation's tools must be routed before the first model call.
    builder.wait_for_mcp = true;
    let (service, machine) = build_runtime_backed_service_with_default_reconfigure_host(
        builder,
        4,
        bundle,
        root.join(format!("config-state-{agent}.json")),
    )
    .expect("compose the runtime-backed service");
    // The realm's one owner holds its scripted controller credential from
    // the open: published once, for this fixture's own identity.
    meerkat_core::publish_token_lifecycle_acquired_for_identity_within(
        &machine.generated_auth_lease_handle(),
        model.selection().credential(),
        &meerkat_core::auth::PersistedTokens::api_key("synthetic-stock-prompt-credential"),
        tokio::time::Instant::now() + WAIT,
    )
    .await
    .expect("controller credential");
    StockRealm {
        model,
        machine,
        service,
        stock,
    }
}

impl StockRealm {
    /// A stock session prepared like the stock CLI prepares it: bindings,
    /// the agent bound to the registration, the session built on those
    /// bindings with the realm's installations, then its executor.
    async fn session(&self, servers: Vec<McpServerConfig>) -> StockSession {
        self.session_with(servers, None).await
    }

    /// [`Self::session`], with the host's own tools composed into the build.
    async fn session_with(
        &self,
        servers: Vec<McpServerConfig>,
        external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
    ) -> StockSession {
        self.session_built(servers, external_tools, None).await
    }

    /// [`Self::session`] without installations and with the comms tools
    /// mounted under `comms_name`, as a stock session with peers has them.
    async fn session_with_comms(&self, comms_name: &str) -> StockSession {
        self.session_built(Vec::new(), None, Some(comms_name.to_owned()))
            .await
    }

    async fn session_built(
        &self,
        servers: Vec<McpServerConfig>,
        external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>>,
        comms_name: Option<String>,
    ) -> StockSession {
        let seed = Session::new();
        let session_id = seed.id().clone();
        let bindings = self
            .machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings");
        self.stock
            .bind_session_agent(
                &self.machine,
                &session_id,
                servers.iter().map(|server| server.name.as_str()),
            )
            .await
            .expect("the agent binds to the session's registration");
        self.service
            .create_session(CreateSessionRequest {
                model: MODEL.into(),
                prompt: "".into(),
                injected_context: Vec::new(),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    resume_session: Some(seed),
                    resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
                    mcp_servers: servers,
                    external_tools,
                    comms_name,
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("the session is created");
        let witness = self
            .service
            .live_session_actor_witness(&session_id)
            .await
            .expect("live session actor");
        self.machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(
                    PersistentRuntimeExecutor::new(
                        Arc::clone(&self.service),
                        Arc::clone(&self.machine),
                        session_id.clone(),
                    )
                    .with_publication_actor_witness(witness.clone())
                    .expect("the executor holds the live actor's publication authority"),
                ),
            )
            .await
            .expect("executor registration");
        let controller = {
            let lease = self
                .service
                .acquire_live_session_actor_turn_boundary_lease_exact(&witness)
                .await
                .expect("turn boundary lease")
                .expect("live actor");
            self.service
                .pin_controller_client_for_actor(&lease)
                .await
                .expect("pinned controller")
        };
        assert_eq!(controller.selection(), &self.model.selection());
        StockSession {
            session_id,
            controller,
        }
    }

    /// The operator's prompt through `bind_prompt`, the ordinary accept and
    /// the original's admission; then its live and durable completions.
    async fn prompt(
        &self,
        session: &StockSession,
        text: &str,
    ) -> Result<(meerkat_core::InputId, String), StockGovernanceError> {
        let (input, pending) = self
            .stock
            .bind_prompt(
                &self.machine,
                &session.session_id,
                Input::Prompt(PromptInput::new(text, None)),
                session.controller.clone(),
            )
            .await?;
        Ok(self.admitted(session, input, pending).await)
    }

    /// A host-authenticated caller's input through `bind_caller_prompt`,
    /// the ordinary accept and the original's admission; then its live and
    /// durable completions.
    async fn caller_prompt(
        &self,
        session: &StockSession,
        text: &str,
        caller: &StockAuthenticatedCaller,
    ) -> Result<(meerkat_core::InputId, String), StockGovernanceError> {
        let (input, pending) = self
            .stock
            .bind_caller_prompt(
                &self.machine,
                &session.session_id,
                Input::Prompt(PromptInput::new(text, None)),
                session.controller.clone(),
                caller,
            )
            .await?;
        Ok(self.admitted(session, input, pending).await)
    }

    /// Accept a bound input, admit its original, and read its live and
    /// durable completions.
    async fn admitted(
        &self,
        session: &StockSession,
        input: Input,
        pending: meerkat::governed_realm::stock::originals::PendingOriginal,
    ) -> (meerkat_core::InputId, String) {
        let input_id = input.id().clone();
        let (_, completion) = self
            .machine
            .accept_input_with_completion(&session.session_id, input)
            .await
            .expect("native admission");
        pending.admit().expect("the original is held as admitted");
        let live = tokio::time::timeout(WAIT, completion.expect("completion waiter").wait())
            .await
            .expect("the governed run settles")
            .expect("the live waiter releases the result to the current destination");
        let durable = self
            .machine
            .input_terminal_completion(&session.session_id, &input_id)
            .await
            .expect("durable terminal read")
            .expect("the input's terminal completion");
        let (CompletionOutcome::Completed(live), CompletionOutcome::Completed(read)) =
            (&live, &durable)
        else {
            panic!("live {live:?} and durable {durable:?} completions are both completed")
        };
        assert_eq!(
            live.text, read.text,
            "the live and durable completions carry the same result"
        );
        (input_id, read.text.clone())
    }

    async fn audit(
        &self,
        session: &StockSession,
        input_id: &meerkat_core::InputId,
    ) -> Vec<StoredAuthorizationAuditObservation> {
        let stored: StoredInputState = self
            .machine
            .input_state(&session.session_id, input_id)
            .await
            .expect("native row query")
            .expect("the admitted input's row");
        #[derive(serde::Deserialize)]
        struct AuditProjection {
            #[serde(default)]
            authorization_audit: Vec<StoredAuthorizationAuditObservation>,
        }
        serde_json::from_value::<AuditProjection>(serde_json::to_value(&stored).expect("row"))
            .expect("row audit")
            .authorization_audit
    }

    /// End this process's composition: tear each session's registration down
    /// to terminal, discard its live actor and wait until the machine (with
    /// the controller credential's lifecycle and the grant owner's lease) is
    /// released, as a process exit would.
    async fn close(self, sessions: Vec<StockSession>) {
        for session in &sessions {
            self.machine
                .unregister_current_session_registration_until_terminal(&session.session_id)
                .await
                .expect("the session's registration reaches terminal teardown");
            self.service
                .discard_live_session(&session.session_id)
                .await
                .expect("the session's live actor is discarded");
        }
        let machine = Arc::downgrade(&self.machine);
        drop(sessions);
        drop(self);
        tokio::time::timeout(WAIT, async {
            while machine.upgrade().is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the realm's machine is released");
    }
}

// ---------------------------------------------------------------------------
// The scripted model
// ---------------------------------------------------------------------------

/// One model step: what the request before it must show, and the answer.
enum Step {
    Call {
        id: &'static str,
        name: &'static str,
        args: Value,
    },
    /// Several sibling tool calls in one model response.
    Calls(Vec<(&'static str, &'static str, Value)>),
    Finish(&'static str),
}

/// A scripted physical transport that only answers governed requests: every
/// request passes its native controller authorization first. It records the
/// tools each request offered and every request's messages.
struct ScriptedModel {
    /// The fixture's own controller credential account.
    account: &'static str,
    script: Vec<Step>,
    requests: Mutex<Vec<Vec<Message>>>,
    offered: Mutex<Vec<BTreeSet<String>>>,
    /// Set for the model of a trusted host whose access fails after a tool
    /// round: it answers by what a request carries, not by the script.
    failing_host: Option<FailingHost>,
}

/// What a model keeps whose trusted host's access fails after a tool round.
struct FailingHost {
    access: Arc<HostAccess>,
    /// Whether the host's access has been made unavailable yet.
    failed: std::sync::atomic::AtomicBool,
    /// The typed error of every request whose authorization was refused.
    refused: Mutex<Vec<String>>,
}

/// What a model behind a failing host answers once its request carries the
/// read's result.
const AFTER_THE_READ: &str = "entry-3 was read";

impl ScriptedModel {
    fn new(account: &'static str, script: Vec<Step>) -> Arc<Self> {
        Arc::new(Self {
            account,
            script,
            requests: Mutex::default(),
            offered: Mutex::default(),
            failing_host: None,
        })
    }

    /// A model that asks for the ledger's read while its request carries no
    /// tool result and answers [`AFTER_THE_READ`] once it does. As its first
    /// request with a tool result arrives it makes `access` unavailable,
    /// before that request's authorization is asked for: the model call that
    /// follows the tool round is the first the host cannot answer for. A
    /// request whose authorization is refused is answered as a provider
    /// client answers it, with the refusal's typed error, and is kept in
    /// [`Self::refused`], not among the requests.
    fn behind_a_host_that_fails_after_a_round(
        account: &'static str,
        access: Arc<HostAccess>,
    ) -> Arc<Self> {
        Arc::new(Self {
            account,
            script: Vec::new(),
            requests: Mutex::default(),
            offered: Mutex::default(),
            failing_host: Some(FailingHost {
                access,
                failed: std::sync::atomic::AtomicBool::new(false),
                refused: Mutex::default(),
            }),
        })
    }

    /// The typed error of every request whose authorization was refused.
    fn refused(&self) -> Vec<String> {
        self.failing_host
            .as_ref()
            .map(|host| host.refused.lock().expect("refused").clone())
            .unwrap_or_default()
    }

    /// One request of a model behind a failing host.
    fn answer_behind_a_failing_host<'a>(
        &'a self,
        request: &'a PreparedLlmRequest,
        host: &'a FailingHost,
    ) -> LlmStream<'a> {
        let messages = request.request().messages.clone();
        let carries_a_result = messages
            .iter()
            .any(|message| matches!(message, Message::ToolResults { .. }));
        if carries_a_result && !host.failed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            host.access
                .answer(Err(OperationAuthorizationError::Unavailable));
        }
        let check = request
            .authorization()
            .expect("native work reaches the provider")
            .prepare(model_facts(self.account))
            .and_then(|check| check.current());
        let check = match check {
            Ok(check) => check,
            Err(error) => {
                let error = LlmError::from_operation_authorization(error);
                host.refused
                    .lock()
                    .expect("refused")
                    .push(error.to_string());
                return Box::pin(futures::stream::once(async move {
                    Err::<LlmEvent, LlmError>(error)
                }));
            }
        };
        check
            .observe_entry(meerkat_core::OperationEntryBoundary::ModelRequest)
            .expect("transport entry");
        check
            .observe_outcome(OperationObservedOutcome::HttpResponse { status: 200 })
            .expect("fixture response");
        self.offered.lock().expect("offered").push(
            request
                .request()
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let index = {
            let mut requests = self.requests.lock().expect("requests");
            requests.push(messages);
            requests.len() - 1
        };
        if carries_a_result {
            Box::pin(futures::stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: AFTER_THE_READ.into(),
                    meta: None,
                }),
                done(StopReason::EndTurn),
            ]))
        } else {
            Box::pin(futures::stream::iter(vec![
                Ok(LlmEvent::ToolCallComplete {
                    id: format!("read-{index}").into(),
                    name: READ_ENTRY.into(),
                    args: json!({"entry": "entry-3"}),
                    meta: None,
                }),
                done(StopReason::ToolUse),
            ]))
        }
    }

    fn selection(&self) -> ControllerModelSelection {
        selection(self.account)
    }

    fn requests(&self) -> Vec<Vec<Message>> {
        self.requests.lock().expect("requests").clone()
    }

    fn offered(&self) -> Vec<BTreeSet<String>> {
        self.offered.lock().expect("offered").clone()
    }

    /// The tool result for `call_id` the model received in request `index`.
    fn feedback(&self, index: usize, call_id: &str) -> ToolResult {
        self.requests()[index]
            .iter()
            .find_map(|message| match message {
                Message::ToolResults { results, .. } => results
                    .iter()
                    .find(|result| result.tool_use_id == call_id)
                    .cloned(),
                _ => None,
            })
            .unwrap_or_else(|| panic!("request {index} carries the result of {call_id}"))
    }
}

fn done(stop_reason: StopReason) -> Result<LlmEvent, LlmError> {
    Ok(LlmEvent::Done {
        outcome: LlmDoneOutcome::success(stop_reason),
    })
}

#[async_trait]
impl LlmClient for ScriptedModel {
    fn plain_model_route(
        &self,
        logical_model: &str,
    ) -> Result<meerkat_llm_core::PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        if logical_model != MODEL {
            return Err(meerkat_core::ControllerFactsUnavailable);
        }
        meerkat_llm_core::PlainModelRoute::new(ENDPOINT, MODEL)
    }
    fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
        Some(selection(self.account))
    }
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, _: &'a LlmRequest) -> LlmStream<'a> {
        panic!("governed work must reach the prepared provider entry")
    }
    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        if let Some(host) = &self.failing_host {
            return self.answer_behind_a_failing_host(request, host);
        }
        let check = request
            .authorization()
            .expect("native work reaches the provider")
            .prepare(model_facts(self.account))
            .expect("native controller authorization")
            .current()
            .expect("final controller entry check");
        check
            .observe_entry(meerkat_core::OperationEntryBoundary::ModelRequest)
            .expect("transport entry");
        check
            .observe_outcome(OperationObservedOutcome::HttpResponse { status: 200 })
            .expect("fixture response");
        self.offered.lock().expect("offered").push(
            request
                .request()
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect(),
        );
        let index = {
            let mut requests = self.requests.lock().expect("requests");
            requests.push(request.request().messages.clone());
            requests.len() - 1
        };
        match self.script.get(index) {
            Some(Step::Call { id, name, args }) => Box::pin(futures::stream::iter(vec![
                Ok(LlmEvent::ToolCallComplete {
                    id: (*id).into(),
                    name: (*name).into(),
                    args: args.clone(),
                    meta: None,
                }),
                done(StopReason::ToolUse),
            ])),
            Some(Step::Calls(calls)) => Box::pin(futures::stream::iter(
                calls
                    .iter()
                    .map(|(id, name, args)| {
                        Ok(LlmEvent::ToolCallComplete {
                            id: (*id).into(),
                            name: (*name).into(),
                            args: args.clone(),
                            meta: None,
                        })
                    })
                    .chain([done(StopReason::ToolUse)])
                    .collect::<Vec<_>>(),
            )),
            Some(Step::Finish(text)) => Box::pin(futures::stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: (*text).into(),
                    meta: None,
                }),
                done(StopReason::EndTurn),
            ])),
            None => panic!("unexpected model request {index}"),
        }
    }
    fn provider(&self) -> Provider {
        Provider::Anthropic
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Observations
// ---------------------------------------------------------------------------

fn server_calls(log: &Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.contains("\"method\":\"tools/call\""))
        .map(str::to_owned)
        .collect()
}

async fn wait_listed(log: &Path) {
    tokio::time::timeout(WAIT, async {
        while !std::fs::read_to_string(log)
            .unwrap_or_default()
            .contains("tools/list")
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the installation listed its tools");
}

/// The prepared/entry/outcome observations of the tool call `call_id`.
fn tool_audit<'a>(
    audit: &'a [StoredAuthorizationAuditObservation],
    call_id: &str,
) -> Vec<&'a AuditObservation> {
    let operation = audit
        .iter()
        .find_map(|record| match &record.observation.observation {
            AuditObservation::Prepared { target, .. }
            | AuditObservation::Refused { target, .. } => match target.as_ref() {
                AuditTarget::Tool {
                    call_id: observed, ..
                } if observed == call_id => Some(record.observation.operation_id.clone()),
                _ => None,
            },
            _ => None,
        });
    let Some(operation) = operation else {
        return Vec::new();
    };
    audit
        .iter()
        .filter(|record| record.observation.operation_id == operation)
        .map(|record| &record.observation.observation)
        .collect()
}

fn server_call_params(log: &Path) -> Vec<(String, Value)> {
    server_calls(log)
        .iter()
        .map(|line| {
            let request: Value = serde_json::from_str(line).expect("a JSON-RPC request line");
            (
                request["params"]["name"]
                    .as_str()
                    .expect("the called operation")
                    .to_owned(),
                request["params"]["arguments"].clone(),
            )
        })
        .collect()
}

/// Fixture isolation only: the cases take turns and each ends its
/// composition before the next starts. Each fixture has its own controller
/// credential identity, published once by its realm's owner at open. An
/// earlier variant that published after the session was created was
/// intermittently refused with "controller credential authority is
/// unavailable"; the captured cause was the realm's SQLite runtime store
/// refusing its non-waiting controller-custody open while busy ("current
/// schema catalog is not ready without waiting", once "database is
/// locked"). That is neither a global credential lifecycle rule nor a rule
/// about pinned controllers. Publishing at open meets the same busy custody
/// under load, so the open retries only that typed Busy refusal, until WAIT.
static CONTROLLER_CREDENTIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What every request of a governed session here is offered before its
/// agent loads anything: the two catalog tools and, in a build that can be
/// compacted (the `session-compaction` feature, under which the factory
/// mounts it), the agent's handover tool. The stock governed realm does not
/// hide that tool, so governed work is offered it by name.
fn standing_offer() -> BTreeSet<String> {
    let mut names: BTreeSet<String> = [TOOL_CATALOG_SEARCH_NAME, TOOL_CATALOG_LOAD_NAME]
        .map(str::to_owned)
        .into();
    if cfg!(feature = "session-compaction") {
        names.insert(meerkat_core::COMPACTION_HANDOVER_TOOL_NAME.to_owned());
    }
    names
}

// ---------------------------------------------------------------------------
// The governed prompt
// ---------------------------------------------------------------------------

/// The operator's prompt through the stock composition: the installation's
/// operations are deferred catalog entries; the agent loads the read and the
/// delete; in one model response it calls both. The stock owner refuses the
/// delete (its grant names only the read) as that call's typed feedback,
/// the read reaches the server with its exact arguments, and the original
/// continues to its final answer. Every request is offered exactly
/// [`standing_offer`] and the operations loaded by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_prompt_loads_reads_and_has_its_write_refused() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    let paths = provision(root.path(), &log, "controller-operator-prompt").await;
    let model = ScriptedModel::new(
        "controller-operator-prompt",
        vec![
            Step::Call {
                id: "load",
                name: TOOL_CATALOG_LOAD_NAME,
                args: json!({"names": [READ, DELETE]}),
            },
            Step::Calls(vec![
                ("delete", DELETE, json!({"record": "record-7"})),
                ("read", READ, json!({"record": "record-7"})),
            ]),
            Step::Finish(FINAL),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(installed(&paths).await).await;
    wait_listed(&log).await;

    let (input_id, text) = realm
        .prompt(
            &session,
            "Load the records tools, then delete and read record-7",
        )
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL);

    let with_loaded: BTreeSet<String> = standing_offer()
        .into_iter()
        .chain([READ, DELETE].map(str::to_owned))
        .collect();
    assert_eq!(
        model.offered(),
        vec![standing_offer(), with_loaded.clone(), with_loaded],
        "the operations are deferred until loaded, then exactly the loaded ones are offered, \
         beside what every request is offered"
    );
    let load = model.feedback(1, "load");
    assert!(!load.is_error, "{}", load.text_content());
    let loaded: Value = serde_json::from_str(&load.text_content()).expect("load response");
    assert_eq!(loaded["accepted_names"], json!([DELETE, READ]), "{loaded}");
    let delete = model.feedback(2, "delete");
    assert!(delete.is_error, "{}", delete.text_content());
    assert_eq!(delete.text_content(), DELETE_REFUSAL);
    let read = model.feedback(2, "read");
    assert!(!read.is_error, "{}", read.text_content());
    assert_eq!(read.text_content(), ANSWER);
    assert_eq!(
        server_call_params(&log),
        vec![(READ.to_owned(), json!({"record": "record-7"}))],
        "only the permitted read reaches the server"
    );

    let audit = realm.audit(&session, &input_id).await;
    assert!(
        matches!(
            tool_audit(&audit, "delete").first(),
            Some(AuditObservation::Refused {
                reason: OperationRefusalKind::Denied,
                ..
            })
        ),
        "the stock owner refuses the delete operation-locally"
    );
    for call in ["load", "read"] {
        let observed = tool_audit(&audit, call);
        assert!(
            matches!(observed.first(), Some(AuditObservation::Prepared { .. })),
            "{call} was prepared under the stock policy"
        );
        assert!(
            observed
                .iter()
                .any(|observation| matches!(observation, AuditObservation::Entry { .. })),
            "{call} reached its native entry"
        );
    }
    realm.close(vec![session]).await;
}

/// The exact typed feedback the model receives for the refused delete: the
/// owner denied it before the tool ran, which the payload says.
const DELETE_REFUSAL: &str = r#"{"data":{"kind":"denied","tool_invoked":false},"error":"operation_refused","message":"operation unavailable under current authorization"}"#;

/// What the scripted agent says after its handover call came back refused.
#[cfg(feature = "session-compaction")]
const WENT_ON: &str = "the handover was refused; going on";

/// The receipts of the handover tool that `results` hold: the structured
/// answer of an accepted call, read as a compaction reads it.
#[cfg(feature = "session-compaction")]
fn handover_receipts_of(results: &[ToolResult]) -> Vec<std::collections::BTreeMap<String, Value>> {
    results
        .iter()
        .flat_map(|result| result.content.iter())
        .filter_map(|block| block.structured_data())
        .filter_map(meerkat_core::CompactionHandoverReceipt::recorded_members)
        .collect()
}

/// The receipts of the handover tool that the tool results in `messages`
/// hold. A handover is recorded nowhere else until a compaction folds it:
/// the accepted call's receipt in the transcript is the record.
#[cfg(feature = "session-compaction")]
fn handover_receipts(messages: &[Message]) -> Vec<std::collections::BTreeMap<String, Value>> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::ToolResults { results, .. } => Some(handover_receipts_of(results)),
            _ => None,
        })
        .flatten()
        .collect()
}

/// A governed call of the handover tool in the stock realm: the tool is
/// offered ([`standing_offer`]) and its call is denied before the tool runs.
/// The grant owner denies it: a memory operation uses only a grant selected
/// for exactly the scope it reaches, and the grants this realm's operator
/// issued (the catalog, the records read, the controller) select none.
/// Behind the grant owner the stock policy maps no operation for that write
/// either. The model gets the refusal as that call's result and the run goes
/// on to its final answer. Nothing is recorded: neither the context the
/// model is sent next nor the stored session, which holds the refused call's
/// result, holds a receipt of the tool.
#[cfg(feature = "session-compaction")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_prompt_has_its_handover_call_refused_and_records_nothing() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    let paths = provision(root.path(), &log, "controller-operator-handover").await;
    let handover = json!({"next_actions": ["look at record-7"]});
    let model = ScriptedModel::new(
        "controller-operator-handover",
        vec![
            Step::Call {
                id: "handover",
                name: meerkat_core::COMPACTION_HANDOVER_TOOL_NAME,
                args: handover.clone(),
            },
            Step::Finish(WENT_ON),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(installed(&paths).await).await;
    wait_listed(&log).await;

    let (input_id, text) = realm
        .prompt(&session, "Write your handover")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, WENT_ON, "the run goes on after the refusal");

    assert_eq!(
        model.offered(),
        vec![standing_offer(), standing_offer()],
        "the handover tool is offered before and after its refused call"
    );
    let refusal = model.feedback(1, "handover");
    assert!(refusal.is_error, "{}", refusal.text_content());
    assert_eq!(refusal.text_content(), HANDOVER_REFUSAL);

    let audit = realm.audit(&session, &input_id).await;
    let observed = tool_audit(&audit, "handover");
    assert!(
        matches!(
            observed.first(),
            Some(AuditObservation::Refused {
                reason: OperationRefusalKind::Denied,
                ..
            })
        ),
        "the grant owner denies the call: {observed:?}"
    );
    assert!(
        !observed
            .iter()
            .any(|observation| matches!(observation, AuditObservation::Entry { .. })),
        "the refused call never reaches the tool's entry"
    );

    // The control of the two reads below: the answer of an accepted call,
    // built as the tool builds it, is read as one receipt.
    let accepted = meerkat_core::CompactionHandoverReceipt::new(
        serde_json::from_value(handover).expect("the call's arguments are a handover edit"),
    );
    let answer = ToolResult::with_blocks(
        "accepted".to_string(),
        vec![
            meerkat_core::types::ContentBlock::structured(&accepted).expect("the receipt encodes"),
        ],
        false,
    );
    assert_eq!(
        handover_receipts_of(&[answer]).len(),
        1,
        "the answer of an accepted call is read as a receipt"
    );

    let sent = model.requests();
    assert_eq!(
        handover_receipts(sent.last().expect("the request after the call")),
        Vec::new(),
        "the context after the refused call holds no receipt"
    );
    let stored = realm
        .service
        .load_authoritative_session(&session.session_id)
        .await
        .expect("load the authoritative session")
        .expect("the session exists");
    assert!(
        stored.messages().iter().any(|message| matches!(
            message,
            Message::ToolResults { results, .. }
                if results
                    .iter()
                    .any(|result| result.tool_use_id == "handover" && result.is_error)
        )),
        "the stored session holds the refused call's result"
    );
    assert_eq!(
        handover_receipts(stored.messages()),
        Vec::new(),
        "the stored session holds no receipt"
    );
    realm.close(vec![session]).await;
}

/// The exact typed feedback the model receives for the refused handover
/// call: the same refusal a denied operation gets, which says that the tool
/// was not invoked.
#[cfg(feature = "session-compaction")]
const HANDOVER_REFUSAL: &str = r#"{"data":{"kind":"denied","tool_invoked":false},"error":"operation_refused","message":"operation unavailable under current authorization"}"#;

/// The stock governed turn's own call of `acknowledge_arrival`, on a real
/// stock session with the comms tools mounted and the session's own
/// acknowledgement authority attached by the factory. The stock owner maps
/// no acknowledgement target, so the operator's own turn (the stock ingress,
/// no contributor) finds the call's authorization unavailable before the
/// session's authority is asked: the model reads that typed error, never an
/// answer about the id, and nothing is recorded. The turn continues to its
/// final answer.
///
/// The id names no arrival of this session (a stock governed session admits
/// no peer delivery), so an acknowledgement that reached the session's
/// authority would answer `no_acknowledgeable_arrival`: the two readings
/// cannot be confused. The control beside this row is the ungoverned session
/// of the facade's `an_ungoverned_session_acknowledges_a_peer_arrival_by_the_id_its_notice_shows`,
/// which acknowledges a real arrival through the same tool.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_governed_turn_is_refused_an_arrival_acknowledgement() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-operator-acknowledge").await;
    let shown = uuid::Uuid::new_v4().to_string();
    const REFUSED: &str = "the acknowledgement was refused";
    let model = ScriptedModel::new(
        "controller-operator-acknowledge",
        vec![
            Step::Call {
                id: "acknowledge",
                name: "acknowledge_arrival",
                args: json!({ "delivery_id": shown }),
            },
            Step::Finish(REFUSED),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session_with_comms("stock-acknowledge").await;

    let (input_id, text) = realm
        .prompt(&session, "Acknowledge the arrival you were shown")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, REFUSED);

    assert!(
        model.offered()[0].contains("acknowledge_arrival"),
        "the session is offered the tool: {:?}",
        model.offered()[0]
    );
    let feedback = model.feedback(1, "acknowledge");
    println!(
        "what the agent reads for a governed acknowledge_arrival: {}",
        feedback.text_content()
    );
    assert!(feedback.is_error, "{}", feedback.text_content());
    assert_eq!(feedback.text_content(), ACKNOWLEDGE_REFUSAL);
    assert!(
        !feedback
            .text_content()
            .contains("no_acknowledgeable_arrival")
            && !feedback.text_content().contains(&shown),
        "the refusal comes before the session's authority reads the id"
    );

    // Authorization that is unavailable prepares nothing: the audit holds no
    // prepared and no refused operation of the call, and so no entry of one.
    let audit = realm.audit(&session, &input_id).await;
    let observed = tool_audit(&audit, "acknowledge");
    assert!(
        observed.is_empty(),
        "no operation of the acknowledgement was prepared or entered: {observed:?}"
    );
    realm.close(vec![session]).await;
}

/// The exact typed feedback the model receives for the refused
/// acknowledgement: the stock owner maps no acknowledgement target, so the
/// operation's authorization is unavailable and the tool never ran.
const ACKNOWLEDGE_REFUSAL: &str = r#"{"error":"operation_authorization_unavailable","message":"operation authorization unavailable"}"#;

// ---------------------------------------------------------------------------
// The realm owner's review rules on a composition that installs no review
// ---------------------------------------------------------------------------

/// The review rule for the records read as the realm's trusted host writes
/// it into the realm's own document, with `tier_lines`: the tier and, for
/// R3, the consent assurance an R3 rule must state.
fn records_read_rule(tier_lines: &str) -> String {
    format!(
        "\n[[governance.review.rules]]\n\
         target = {{ kind = \"mcp_operation\", server = \"{RECORDS}\", operation = \"{READ}\" }}\n\
         {tier_lines}\n"
    )
}

/// A reviewer the realm's document names. The composition of these rows
/// builds none: like stock `rkat`, it installs no operation review.
const NAMED_REVIEWER: &str = "\n[governance.review.reviewer]\n\
    identity = { model = \"claude-sonnet-4-5\", provider = \"anthropic\" }\n\
    max_output_tokens = 64\n";

/// The exact typed feedback for an R2 operation where no reviewer is
/// installed: the review is unavailable, and the operation did not enter.
const REVIEWER_MISSING: &str = r#"{"data":{"kind":"reviewer_missing"},"error":"review_unavailable","message":"operation reviewer is not installed"}"#;

/// The exact typed feedback for an R3 operation where no human route is
/// installed: the review is unsatisfied, and no approval was issued (the
/// payload carries no approval id).
const HUMAN_CONSENT_REQUIRED: &str = r#"{"data":{"kind":"human_consent_required"},"error":"review_unsatisfied","message":"this action requires human consent"}"#;

/// The realm's own document puts the records read above R1 (`tier_lines`,
/// with `reviewer` when the document also names one), and the realm opens on
/// a composition that installs no operation review and no human route, as
/// stock `rkat` opens it. The agent loads the read its grant allows and
/// calls it: the call's result is exactly `refusal`, the server is connected
/// and never called, the read is prepared under the stock policy and never
/// reaches its native entry, and the run goes on to its final answer.
async fn ruled_read_is_refused(
    account: &'static str,
    tier_lines: &str,
    reviewer: Option<&str>,
    refusal: &str,
) {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    let paths = provision(root.path(), &log, account).await;
    // The trusted host administers the review section in the realm's own
    // document (an ordinary config write could not); the open reads it.
    let mut document = std::fs::read_to_string(&paths.config_path).expect("the realm's document");
    document.push_str(&records_read_rule(tier_lines));
    document.push_str(reviewer.unwrap_or_default());
    std::fs::write(&paths.config_path, document).expect("the realm's review section");
    let model = ScriptedModel::new(
        account,
        vec![
            Step::Call {
                id: "load",
                name: TOOL_CATALOG_LOAD_NAME,
                args: json!({"names": [READ]}),
            },
            Step::Call {
                id: "read",
                name: READ,
                args: json!({"record": "record-7"}),
            },
            Step::Finish(FINAL),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(installed(&paths).await).await;
    wait_listed(&log).await;

    let (input_id, text) = realm
        .prompt(&session, "Load the records read, then read record-7")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL, "the run goes on to its final answer");

    // The rule raises only the operation it names: the catalog load is R1.
    let load = model.feedback(1, "load");
    assert!(!load.is_error, "{}", load.text_content());
    let loaded: Value = serde_json::from_str(&load.text_content()).expect("load response");
    assert_eq!(loaded["accepted_names"], json!([READ]), "{loaded}");
    let read = model.feedback(2, "read");
    assert!(
        read.is_error,
        "the ruled read is refused, not answered: {}",
        read.text_content()
    );
    assert_eq!(read.text_content(), refusal);
    assert_eq!(
        server_calls(&log),
        Vec::<String>::new(),
        "the ruled read never reaches the server"
    );

    let audit = realm.audit(&session, &input_id).await;
    let observed = tool_audit(&audit, "read");
    assert!(
        matches!(observed.first(), Some(AuditObservation::Prepared { .. })),
        "the read was prepared under the stock policy: its grant allows it"
    );
    assert!(
        !observed
            .iter()
            .any(|observation| matches!(observation, AuditObservation::Entry { .. })),
        "the ruled read never reached its native entry"
    );
    realm.close(vec![session]).await;
}

/// An R2 rule and no reviewer in the document: the read is refused with the
/// typed unavailable review, because no reviewer is installed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_r2_rule_without_a_reviewer_refuses_the_ruled_read() {
    ruled_read_is_refused(
        "controller-review-rule-r2",
        "tier = \"r2\"",
        None,
        REVIEWER_MISSING,
    )
    .await;
}

/// An R2 rule and a reviewer the document names: a composition that
/// installs no operation review builds no reviewer from the document, so
/// the refusal is the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_r2_rule_with_a_reviewer_named_still_refuses_the_ruled_read() {
    ruled_read_is_refused(
        "controller-review-rule-r2-named",
        "tier = \"r2\"",
        Some(NAMED_REVIEWER),
        REVIEWER_MISSING,
    )
    .await;
}

/// An R3 rule: with no human route the read is refused at once with the
/// typed unsatisfied review, and no approval is issued.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_r3_rule_refuses_the_ruled_read_without_an_approval() {
    ruled_read_is_refused(
        "controller-review-rule-r3",
        "tier = \"r3\"\nconsent_assurance = \"device_trusted\"",
        None,
        HUMAN_CONSENT_REQUIRED,
    )
    .await;
}

/// Another agent with its own valid controller and worker grants, whose
/// worker grant does not cover the records installation, is refused that
/// installation: its session is never offered the records operations,
/// loading the read from its catalog selects nothing, nothing reaches the
/// server, and its original still completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_agent_is_refused_the_records_installation() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    let paths = provision(root.path(), &log, "controller-other-agent").await;
    let model = ScriptedModel::new(
        "controller-other-agent",
        vec![
            Step::Call {
                id: "load",
                name: TOOL_CATALOG_LOAD_NAME,
                args: json!({"names": [READ]}),
            },
            Step::Finish(FINAL),
        ],
    );
    let realm = open_as(root.path(), OTHER_AGENT, model.clone()).await;
    let session = realm.session(installed(&paths).await).await;
    let (_, text) = realm
        .prompt(&session, "Read record-7")
        .await
        .expect("the other agent's own prompt is bound");
    assert_eq!(text, FINAL);
    let offered = model.offered();
    assert!(
        offered
            .iter()
            .all(|tools| !tools.contains(READ) && !tools.contains(LIST) && !tools.contains(DELETE)),
        "the other agent is never offered the records operations: {offered:?}"
    );
    let load = model.feedback(1, "load");
    assert!(!load.is_error, "{}", load.text_content());
    let loaded: Value = serde_json::from_str(&load.text_content()).expect("load response");
    assert_eq!(
        loaded,
        json!({
            "catalog_exact": true,
            "accepted_names": [],
            "noop_names": [],
            "resolutions": [{"name": READ, "accepted": false, "rejected_reason": "unknown_key"}],
        }),
        "the records read is not in the other agent's catalog"
    );
    assert!(
        !log.exists(),
        "no MCP request was observed for the records installation"
    );
    realm.close(vec![session]).await;
}

/// An agent the operator issued no grants to is refused locally and typed
/// at `bind_prompt`: no input is submitted, no model request runs and
/// nothing reaches the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_without_a_grant_is_refused_before_any_model() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    let paths = provision(root.path(), &log, "controller-ungranted-agent").await;
    let model = ScriptedModel::new("controller-ungranted-agent", vec![Step::Finish(FINAL)]);
    let realm = open_as(root.path(), UNGRANTED_AGENT, model.clone()).await;
    assert!(!realm.stock.has_grant_selection());
    let session = realm.session(installed(&paths).await).await;
    let refused = realm.prompt(&session, "Read record-7").await;
    assert!(
        matches!(refused, Err(StockGovernanceError::GrantsUnavailable)),
        "{:?}",
        refused.map(drop)
    );
    assert!(model.requests().is_empty(), "no model request ran");
    assert!(server_calls(&log).is_empty(), "nothing reaches the server");
    realm.close(vec![session]).await;
}

// ---------------------------------------------------------------------------
// A host-authenticated caller
// ---------------------------------------------------------------------------

/// A trusted host's exact-target decision for its callers: it answers with
/// its current answer and records every question it is asked. Once joined
/// to the composition's publication, every change of its answer is an
/// owner change published there.
struct HostAccess {
    answer: Mutex<Result<(), OperationAuthorizationError>>,
    /// The lifetime of the login the host admits.
    login: Mutex<StockLoginLifetime>,
    asked: Mutex<Vec<(PrincipalRef, PrincipalRef, SessionId)>>,
    publication: Mutex<Option<LocalAuthorizationPublication>>,
}

impl HostAccess {
    fn answering(answer: Result<(), OperationAuthorizationError>) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(answer),
            login: Mutex::new(StockLoginLifetime::UntilRetired),
            asked: Mutex::default(),
            publication: Mutex::default(),
        })
    }

    /// The admitted login's lifetime, set without any owner change: a
    /// deadline is a fact of the login itself, not a host publication.
    fn login(&self, login: StockLoginLifetime) {
        *self.login.lock().expect("login") = login;
    }

    /// Join the host's access facts to the composition's publication, at
    /// quiescent startup.
    fn join(&self, publication: LocalAuthorizationPublication) {
        *self.publication.lock().expect("publication") = Some(publication);
    }

    fn answer(&self, answer: Result<(), OperationAuthorizationError>) {
        let publication = self.publication.lock().expect("publication").clone();
        // Never waits: a publication held by someone else fails here, bounded,
        // instead of blocking a test that holds a binding.
        let _change = publication.as_ref().map(|publication| {
            publication
                .try_begin_owner_change()
                .expect("the publication is free for the host's owner change")
        });
        *self.answer.lock().expect("answer") = answer;
    }
}

impl StockCallerAccess for HostAccess {
    fn authorize_caller(
        &self,
        request: &StockCallerRequest<'_>,
    ) -> Result<StockLoginLifetime, OperationAuthorizationError> {
        self.asked.lock().expect("asked").push((
            request.caller().clone(),
            request.owner().clone(),
            request.session().clone(),
        ));
        let login = *self.login.lock().expect("login");
        (*self.answer.lock().expect("answer")).map(|()| login)
    }
}

fn denied() -> OperationAuthorizationError {
    OperationRefused::new(OperationRefusalKind::Denied).into()
}

/// A human the host authenticated in its own identity domain, with the
/// host's evidence of that authentication.
fn host_caller() -> StockAuthenticatedCaller {
    let human = PrincipalRef::in_domain(
        PrincipalKind::Human,
        "alice",
        TrustDomainId::new("console-idp").expect("domain"),
    )
    .expect("qualified caller");
    let authentication = meerkat_authorization_contracts::evidence::HistoricalEvidenceRef {
        resource: meerkat_authorization_contracts::resource::ResourceRef {
            domain: meerkat_authorization_contracts::constraints::ResourceDomain {
                authority: host_ingress(),
                namespace: "console-logins".into(),
            },
            resource_id: "login-1".into(),
        },
        revision: meerkat_authorization_contracts::evidence::EvidenceId::new("login-1-r1")
            .expect("revision"),
        digest: meerkat_authorization_contracts::evidence::EvidenceDigest::from_array([3; 32]),
    };
    StockAuthenticatedCaller::new(human, authentication).expect("authenticated caller")
}

/// The trusted host's own ingress actor in the realm's trust domain.
fn host_ingress() -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::RuntimeHost,
        "console-host",
        TrustDomainId::new(format!("rkat-realm-{REALM}")).expect("domain"),
    )
    .expect("qualified ingress")
}

/// A caller the trusted host authenticated, distinct from the operator who
/// owns the session, runs only while the host's exact decision for that
/// session allows it. Refused, its input is not bound: the typed refusal
/// returns before any binding and no model request runs. Allowed at the
/// bind but refused before admission, native admission asks again and
/// refuses. Allowed, the same session runs it to completion. The operator's
/// own prompt is refused locally: in this posture it is no requester.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_authenticated_caller_runs_only_while_the_host_allows_it() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-host-caller").await;
    let operator = StockPrincipals::for_local_operator(&realm())
        .expect("local operator")
        .operator;
    let model = ScriptedModel::new("controller-host-caller", vec![Step::Finish(FINAL)]);
    let access = HostAccess::answering(Err(denied()));
    let realm = open_for_host(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
    )
    .await;
    let session = realm.session(Vec::new()).await;
    let operators = realm.prompt(&session, "hello").await;
    assert!(
        matches!(
            operators,
            Err(StockGovernanceError::RequesterUnsupported(_))
        ),
        "{:?}",
        operators.map(drop)
    );
    let caller = host_caller();
    let refused = realm.caller_prompt(&session, "hello", &caller).await;
    assert!(
        matches!(refused, Err(StockGovernanceError::CallerNotAdmitted(error)) if error == denied()),
        "{:?}",
        refused.map(drop)
    );
    access.answer(Ok(()));
    let (input, pending) = realm
        .stock
        .bind_caller_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new("hello", None)),
            session.controller.clone(),
            &caller,
        )
        .await
        .expect("the allowed caller's input binds");
    access.answer(Err(denied()));
    assert!(
        realm
            .machine
            .accept_input_with_completion(&session.session_id, input)
            .await
            .is_err(),
        "native admission asks the host again and refuses"
    );
    drop(pending);
    assert!(model.requests().is_empty(), "no model request ran");
    access.answer(Ok(()));
    let (_, text) = realm
        .caller_prompt(&session, "hello again", &caller)
        .await
        .expect("the allowed caller's input binds");
    assert_eq!(text, FINAL);
    assert_eq!(model.requests().len(), 1);
    let asked = access.asked.lock().expect("asked").clone();
    assert!(!asked.is_empty());
    assert!(
        asked.iter().all(|(who, owner, asked_session)| {
            who == caller.requester() && *owner == operator && *asked_session == session.session_id
        }),
        "the host is asked about the actual caller, owner and session"
    );
    realm.close(vec![session]).await;
}

/// A refused caller's bind changes nothing. On an idle scoped session whose
/// earlier legitimate result is disclosed, a denied and an unavailable
/// caller each get the host's typed answer before any binding, and the
/// operator named as an authenticated caller is refused by the stock
/// requester rule while the host admits it, before the host is asked; the
/// earlier result stays disclosed: the session's binding is unchanged. An
/// allowed caller's bound input carries the caller's own identity.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_caller_leaves_the_sessions_binding_and_results() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-host-binding").await;
    let operator = StockPrincipals::for_local_operator(&realm())
        .expect("local operator")
        .operator;
    let model = ScriptedModel::new("controller-host-binding", vec![Step::Finish(FINAL)]);
    let access = HostAccess::answering(Ok(()));
    let realm = open_for_host(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
    )
    .await;
    let session = realm.session(Vec::new()).await;
    let caller = host_caller();
    let (earlier, text) = realm
        .caller_prompt(&session, "hello", &caller)
        .await
        .expect("the allowed caller's input binds");
    assert_eq!(text, FINAL);
    let disclosed = |outcome: &Result<
        Option<CompletionOutcome>,
        meerkat_runtime::RuntimeDriverError,
    >| {
        matches!(outcome, Ok(Some(CompletionOutcome::Completed(result))) if result.text == FINAL)
    };
    assert!(disclosed(
        &realm
            .machine
            .input_terminal_completion(&session.session_id, &earlier)
            .await
    ));
    for (expected, label) in [
        (denied(), "denied"),
        (OperationAuthorizationError::Unavailable, "unavailable"),
    ] {
        access.answer(Err(expected));
        let refused = realm
            .stock
            .bind_caller_prompt(
                &realm.machine,
                &session.session_id,
                Input::Prompt(PromptInput::new("again", None)),
                session.controller.clone(),
                &caller,
            )
            .await;
        assert!(
            matches!(refused, Err(StockGovernanceError::CallerNotAdmitted(error)) if error == expected),
            "{label}: {:?}",
            refused.map(drop)
        );
        assert!(
            disclosed(
                &realm
                    .machine
                    .input_terminal_completion(&session.session_id, &earlier)
                    .await
            ),
            "{label}: the earlier result stays disclosed, its binding unchanged"
        );
    }
    access.answer(Ok(()));
    // The operator named as an authenticated caller, while the host admits
    // every caller: the stock requester rule refuses it before the host is
    // asked and before any binding.
    let asked = access.asked.lock().expect("asked").len();
    let operator_caller =
        StockAuthenticatedCaller::new(operator.clone(), caller.authentication().clone())
            .expect("a qualified principal");
    let refused = realm
        .stock
        .bind_caller_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new("again", None)),
            session.controller.clone(),
            &operator_caller,
        )
        .await;
    assert!(
        matches!(refused, Err(StockGovernanceError::CallerNotAdmitted(error)) if error == denied()),
        "operator-named: {:?}",
        refused.map(drop)
    );
    assert_eq!(
        access.asked.lock().expect("asked").len(),
        asked,
        "the host is not asked about the operator"
    );
    assert!(
        disclosed(
            &realm
                .machine
                .input_terminal_completion(&session.session_id, &earlier)
                .await
        ),
        "operator-named: the earlier result stays disclosed, its binding unchanged"
    );
    // A host's administrative outcome is a local operator's report: a
    // host-authenticated composition refuses it before any binding.
    let refused = realm
        .stock
        .bind_host_outcome(
            &realm.machine,
            &session.session_id,
            host_outcome(external()),
            session.controller.clone(),
        )
        .await;
    assert!(
        matches!(refused, Err(StockGovernanceError::RequesterUnsupported(_))),
        "a host outcome here: {:?}",
        refused.map(drop)
    );
    let (input, pending) = realm
        .stock
        .bind_caller_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new("again", None)),
            session.controller.clone(),
            &caller,
        )
        .await
        .expect("the allowed caller's input binds");
    let Input::Prompt(prompt) = &input else {
        panic!("a bound prompt");
    };
    let requester = &prompt
        .header
        .authority_association
        .as_ref()
        .expect("the bound association")
        .candidate()
        .requester;
    assert!(requester == caller.requester() && *requester != operator);
    drop(pending);
    drop(input);
    assert_eq!(model.requests().len(), 1);
    realm.close(vec![session]).await;
}

/// A publication that completes while a caller's binding is held before its
/// commit refuses that binding at the commit. The host admits the caller
/// when the binding observes it; while the binding is held immediately
/// before its driver takes the session's machine authority, the host revokes
/// the caller and publishes that change on the composition's publication.
/// The observation is no longer current at the commit, so nothing is bound;
/// observed again, the caller is refused typed, and the session's binding
/// and the disclosure of its earlier result are unchanged. (That the
/// binder's decision runs with the machine authority held is the driver's
/// own fixture.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_caller_revoked_while_its_binding_waits_is_refused_at_the_commit() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-host-commit").await;
    let model = ScriptedModel::new("controller-host-commit", vec![Step::Finish(FINAL)]);
    let access = HostAccess::answering(Ok(()));
    let realm = open_for_host(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
    )
    .await;
    // The host joins its access facts at quiescent startup.
    access.join(realm.stock.authorization_publication());
    let session = realm.session(Vec::new()).await;
    let caller = host_caller();
    let (earlier, text) = realm
        .caller_prompt(&session, "hello", &caller)
        .await
        .expect("the allowed caller's input binds");
    assert_eq!(text, FINAL);
    let (arrived, release) = realm
        .machine
        .arm_scoped_binding_before_machine_authority_test_hook(session.session_id.clone());
    let binding = {
        let stock = Arc::clone(&realm.stock);
        let machine = Arc::clone(&realm.machine);
        let session_id = session.session_id.clone();
        let controller = session.controller.clone();
        let caller = caller.clone();
        tokio::spawn(async move {
            stock
                .bind_caller_prompt(
                    &machine,
                    &session_id,
                    Input::Prompt(PromptInput::new("again", None)),
                    controller,
                    &caller,
                )
                .await
                .map(drop)
        })
    };
    tokio::time::timeout(WAIT, arrived)
        .await
        .expect("the binding reaches its commit")
        .expect("the binding waits at its commit");
    // The host revokes the caller while the binding is held.
    access.answer(Err(denied()));
    drop(release);
    let refused = tokio::time::timeout(WAIT, binding)
        .await
        .expect("the binding settles")
        .expect("the binding task");
    assert!(
        matches!(refused, Err(StockGovernanceError::CallerNotAdmitted(error)) if error == denied()),
        "{refused:?}"
    );
    assert!(
        matches!(
            realm
                .machine
                .input_terminal_completion(&session.session_id, &earlier)
                .await,
            Ok(Some(CompletionOutcome::Completed(result))) if result.text == FINAL
        ),
        "the earlier result stays disclosed, its binding unchanged"
    );

    // The host admits the caller again, for a login with its own deadline.
    // The deadline passes while the binding waits at its commit, and the
    // host publishes nothing: the commit still refuses, by the deadline.
    access.answer(Ok(()));
    let now_ms = u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis(),
    )
    .expect("milliseconds");
    access.login(StockLoginLifetime::ExpiresAt {
        unix_ms: now_ms + 1_000,
    });
    let held_bind = |stock: Arc<StockGovernance>| {
        let machine = Arc::clone(&realm.machine);
        let session_id = session.session_id.clone();
        let controller = session.controller.clone();
        let caller = caller.clone();
        tokio::spawn(async move {
            stock
                .bind_caller_prompt(
                    &machine,
                    &session_id,
                    Input::Prompt(PromptInput::new("again", None)),
                    controller,
                    &caller,
                )
                .await
                .map(drop)
        })
    };
    let (arrived, release) = realm
        .machine
        .arm_scoped_binding_before_machine_authority_test_hook(session.session_id.clone());
    let binding = held_bind(Arc::clone(&realm.stock));
    tokio::time::timeout(WAIT, arrived)
        .await
        .expect("the binding reaches its commit")
        .expect("the binding waits at its commit");
    tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
    drop(release);
    let expired = tokio::time::timeout(WAIT, binding)
        .await
        .expect("the binding settles")
        .expect("the binding task");
    assert!(
        matches!(expired, Err(StockGovernanceError::CallerNotAdmitted(error)) if error == denied()),
        "{expired:?}"
    );
    assert!(
        matches!(
            realm
                .machine
                .input_terminal_completion(&session.session_id, &earlier)
                .await,
            Ok(Some(CompletionOutcome::Completed(result))) if result.text == FINAL
        ),
        "the expired login's refusal keeps the earlier result disclosed, its binding unchanged"
    );

    // A login whose deadline is still ahead commits, held the same way.
    access.login(StockLoginLifetime::ExpiresAt {
        unix_ms: now_ms + 3_600_000,
    });
    let (arrived, release) = realm
        .machine
        .arm_scoped_binding_before_machine_authority_test_hook(session.session_id.clone());
    let binding = held_bind(Arc::clone(&realm.stock));
    tokio::time::timeout(WAIT, arrived)
        .await
        .expect("the binding reaches its commit")
        .expect("the binding waits at its commit");
    drop(release);
    let committed = tokio::time::timeout(WAIT, binding)
        .await
        .expect("the binding settles")
        .expect("the binding task");
    assert!(committed.is_ok(), "{committed:?}");
    assert_eq!(model.requests().len(), 1);
    realm.close(vec![session]).await;
}

// ---------------------------------------------------------------------------
// A host's registered tool bundle
// ---------------------------------------------------------------------------

/// A host's Rust ledger tool bundle: reads and deletes entries and records
/// every call it runs.
#[derive(Default)]
struct Ledger {
    calls: Mutex<Vec<String>>,
}

impl Ledger {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls").clone()
    }
}

#[async_trait]
impl meerkat_core::AgentToolDispatcher for Ledger {
    fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
        [READ_ENTRY, DELETE_ENTRY]
            .map(|name| {
                Arc::new(meerkat_core::ToolDef::new(
                    name,
                    format!("{name} of the ledger"),
                    json!({
                        "type": "object",
                        "properties": {"entry": {"type": "string"}},
                        "required": ["entry"],
                        "additionalProperties": false,
                    }),
                ))
            })
            .into()
    }

    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.calls
            .lock()
            .expect("calls")
            .push(call.name.to_string());
        Ok(meerkat_core::ToolDispatchOutcome::sync_result(
            ToolResult::new(call.id.to_string(), ENTRY.to_string(), false),
        ))
    }
}

/// The ledger, registered by the trusted host under its stable name: a new
/// registration instance each time the host composes it.
fn registered_ledger(ledger: &Arc<Ledger>) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    Arc::new(meerkat_core::RegisteredToolBundleDispatcher::new(
        LEDGER,
        Arc::clone(ledger) as Arc<dyn meerkat_core::AgentToolDispatcher>,
    ))
}

/// The operator grants the default agent exactly the ledger's read. In one
/// model response the agent calls the delete and the read: the delete, with
/// no grant of its own (the agent's catalog grant never covers it), is
/// refused as that call's typed feedback, the read runs on the bundle, and
/// the original completes. The realm's composition is then torn down and
/// the realm reopened in this same process; with the host's fresh
/// registration under the same stable name, the retained grant admits the
/// read again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bundle_operation_runs_beside_its_refused_sibling_and_after_reopen() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-bundle-operation").await;
    let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
    grant_stock_agent(
        root.path(),
        REALM,
        &principals,
        &StockGrantRequest {
            agent: DEFAULT_STOCK_AGENT.to_string(),
            target: StockGrantTarget::ToolBundleOperation {
                bundle: LEDGER.to_string(),
                operation: READ_ENTRY.to_string(),
            },
            expires_in_ms: None,
        },
    )
    .await
    .expect("the operator grants the ledger read");

    let ledger = Arc::new(Ledger::default());
    let model = ScriptedModel::new(
        "controller-bundle-operation",
        vec![
            Step::Calls(vec![
                ("delete", DELETE_ENTRY, json!({"entry": "entry-3"})),
                ("read", READ_ENTRY, json!({"entry": "entry-3"})),
            ]),
            Step::Finish(FINAL),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_ledger(&ledger)))
        .await;
    let (input_id, text) = realm
        .prompt(&session, "Delete and read entry-3")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL);
    let offered = model.offered();
    assert!(
        offered[0].contains(READ_ENTRY) && offered[0].contains(DELETE_ENTRY),
        "the bundle's operations are offered: {offered:?}"
    );
    let delete = model.feedback(1, "delete");
    assert!(delete.is_error, "{}", delete.text_content());
    assert_eq!(delete.text_content(), DELETE_REFUSAL);
    let read = model.feedback(1, "read");
    assert!(!read.is_error, "{}", read.text_content());
    assert_eq!(read.text_content(), ENTRY);
    assert_eq!(
        ledger.calls(),
        vec![READ_ENTRY.to_string()],
        "only the granted read reaches the bundle"
    );
    let audit = realm.audit(&session, &input_id).await;
    assert!(
        matches!(
            tool_audit(&audit, "delete").first(),
            Some(AuditObservation::Refused {
                reason: OperationRefusalKind::Denied,
                ..
            })
        ),
        "the delete is refused operation-locally"
    );
    assert!(
        tool_audit(&audit, "read")
            .iter()
            .any(|observation| matches!(observation, AuditObservation::Entry { .. })),
        "the read reached its native entry"
    );
    realm.close(vec![session]).await;

    // The same process reopens the realm after that teardown: the host
    // composes a fresh registration of the ledger under the same stable
    // name, and the retained grant admits it.
    let reopened_ledger = Arc::new(Ledger::default());
    let model = ScriptedModel::new(
        "controller-bundle-operation",
        vec![
            Step::Call {
                id: "read-again",
                name: READ_ENTRY,
                args: json!({"entry": "entry-3"}),
            },
            Step::Finish(FINAL),
        ],
    );
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_ledger(&reopened_ledger)))
        .await;
    let (_, text) = realm
        .prompt(&session, "Read entry-3 again")
        .await
        .expect("the reopened realm binds the prompt");
    assert_eq!(text, FINAL);
    let read = model.feedback(1, "read-again");
    assert!(!read.is_error, "{}", read.text_content());
    assert_eq!(read.text_content(), ENTRY);
    assert_eq!(reopened_ledger.calls(), vec![READ_ENTRY.to_string()]);
    assert_eq!(
        ledger.calls(),
        vec![READ_ENTRY.to_string()],
        "the old registration is not used"
    );
    realm.close(vec![session]).await;
}

/// The origin of a host's administrative outcome: an external event source.
fn external() -> InputOrigin {
    InputOrigin::External {
        source_name: "connector-finalization".to_owned(),
    }
}

/// An administrative outcome the operator's own process reports, as an
/// external event of `source`.
fn host_outcome(source: InputOrigin) -> ExternalEventInput {
    ExternalEventInput {
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: meerkat_core::lifecycle::InputId::new(),
            timestamp: chrono::Utc::now(),
            source,
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        event_type: "connector_finalization".to_owned(),
        payload: json!({"outcome": "persisted", "generation": 2}),
        blocks: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        render_metadata: None,
        objective_id: None,
    }
}

/// An administrative outcome the operator's own process reports binds as
/// the stock ingress's own original: the requester is the ingress, a
/// runtime host, under the host-outcome labels and this process's own
/// observation, with no represented subject; it is admitted under the
/// operator's grants and its turn runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_outcome_is_the_stock_ingress_own_original() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-host-outcome").await;
    let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
    let model = ScriptedModel::new("controller-host-outcome", vec![Step::Finish(FINAL)]);
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(Vec::new()).await;
    let (input, pending) = realm
        .stock
        .bind_host_outcome(
            &realm.machine,
            &session.session_id,
            host_outcome(external()),
            session.controller.clone(),
        )
        .await
        .expect("the host's outcome binds");
    let Input::ExternalEvent(event) = &input else {
        panic!("a bound external event");
    };
    let association = event
        .header
        .authority_association
        .as_ref()
        .expect("the bound association")
        .candidate();
    assert_eq!(
        association.requester, principals.ingress_actor,
        "the stock ingress itself is the requester"
    );
    assert_eq!(association.requester.kind, PrincipalKind::RuntimeHost);
    assert!(association.represented_subject.is_none());
    assert!(
        association
            .original_work
            .work
            .as_str()
            .starts_with("host-outcome-"),
        "{}",
        association.original_work.work.as_str()
    );
    assert_eq!(
        association.root_event.resource.domain.namespace,
        "host-outcome-events"
    );
    assert_eq!(
        association
            .original_authentication
            .resource
            .domain
            .namespace,
        "host-outcome-authentication"
    );
    let key = event
        .header
        .idempotency_key
        .as_ref()
        .expect("the event key");
    assert!(key.0.starts_with("rkat-host-outcome-"), "{}", key.0);
    let (_, text) = realm.admitted(&session, input, pending).await;
    assert_eq!(text, FINAL);
    assert_eq!(model.requests().len(), 1);
    realm.close(vec![session]).await;
}

/// An external event is no prompt of the operator: `bind_prompt` refuses
/// it, typed and before any write, and a host's outcome binds only as a
/// durable external event of external origin. The refusals come before the
/// session's destination binding: on a session with no registration they
/// are the same, never the destination's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_outcome_binds_only_as_the_hosts_external_event() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-outcome-refusals").await;
    let model = ScriptedModel::new("controller-outcome-refusals", vec![Step::Finish(FINAL)]);
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(Vec::new()).await;
    let unregistered = SessionId::new();
    for target in [&session.session_id, &unregistered] {
        let refused = realm
            .stock
            .bind_prompt(
                &realm.machine,
                target,
                Input::ExternalEvent(host_outcome(external())),
                session.controller.clone(),
            )
            .await;
        assert!(
            matches!(refused, Err(StockGovernanceError::RequesterUnsupported(_))),
            "an event as a prompt: {:?}",
            refused.map(drop)
        );
        for (label, origin) in [
            ("operator", InputOrigin::Operator),
            ("system", InputOrigin::System),
        ] {
            let refused = realm
                .stock
                .bind_host_outcome(
                    &realm.machine,
                    target,
                    host_outcome(origin),
                    session.controller.clone(),
                )
                .await;
            assert!(
                matches!(refused, Err(StockGovernanceError::RequesterUnsupported(_))),
                "{label} origin: {:?}",
                refused.map(drop)
            );
        }
        for (label, durability) in [
            ("derived", InputDurability::Derived),
            ("ephemeral", InputDurability::Ephemeral),
        ] {
            let mut outcome = host_outcome(external());
            outcome.header.durability = durability;
            let refused = realm
                .stock
                .bind_host_outcome(&realm.machine, target, outcome, session.controller.clone())
                .await;
            assert!(
                matches!(refused, Err(StockGovernanceError::RequesterUnsupported(_))),
                "{label} durability: {:?}",
                refused.map(drop)
            );
        }
    }
    assert!(model.requests().is_empty(), "nothing was submitted");
    let (_, text) = realm
        .prompt(&session, "hello")
        .await
        .expect("the operator's prompt still binds");
    assert_eq!(text, FINAL);
    realm.close(vec![session]).await;
}

/// A stock governed realm never admits a host original. The record is a
/// consistency check at submit, so a source holding the observation exactly
/// lets it commit. Drained before the host binds its continuation services
/// (the stock delivery host composes consent notices), the observation stays
/// pending, as the setup signal (`Unbound`) says. Once the host binds a
/// source that holds it but offers no binder (the stock composition offers
/// none), it is refused `NoAdmissibleWorkBinding` and the signal reads
/// `NotOffered`. It is never bound or admitted, and nothing runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_governed_realm_never_admits_a_host_original() {
    use meerkat::{
        HostOriginalFacts, HostOriginalLookup, HostOriginalReadiness, HostOriginalRecord,
    };

    /// Holds the observation exactly, for the submit-time consistency check.
    struct Holds(HostOriginalFacts);

    #[async_trait]
    impl RetainedJobSource for Holds {
        async fn retained_job(
            &self,
            _producer: &ContinuationProducer,
            _job_id: &str,
        ) -> RetainedJobLookup {
            RetainedJobLookup::Absent
        }

        async fn host_original(&self, _namespace: &str, _producer_id: &str) -> HostOriginalLookup {
            HostOriginalLookup::Found(self.0.clone())
        }
    }

    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision(root.path(), &log, "controller-host-original").await;
    let model = ScriptedModel::new("controller-host-original", Vec::new());
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm.session(Vec::new()).await;
    let owner = ContinuationOwner::Session {
        session_id: session.session_id.clone(),
    };
    let delivery = ContinuationDelivery {
        key: ContinuationKey::new("ingest:observation-1").expect("key"),
        result: ContinuationResultRef {
            producer: ContinuationProducer::Host {
                namespace: "app.ingest".into(),
            },
            producer_id: "observation-1".into(),
            result_digest: "sha256:observation-1".into(),
            summary: None,
        },
        body: "a new item arrived".into(),
        handling: ContinuationHandling::Queue,
    };
    let source = Holds(HostOriginalFacts::new(
        owner.clone(),
        delivery.clone(),
        meerkat_runtime::OriginalWorkRef {
            authority: PrincipalRef::in_domain(
                PrincipalKind::ServiceAccount,
                "source-owner",
                TrustDomainId::new("stock-prompt").expect("domain"),
            )
            .expect("qualified"),
            work: meerkat_authorization_contracts::evidence::EvidenceId::new("observation-1")
                .expect("id"),
        },
    ));
    let record = HostOriginalRecord::from_owner(&source, "app.ingest", "observation-1")
        .await
        .expect("read the source")
        .expect("the source holds the observation");
    let inbox = meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
        meerkat_runtime::InMemoryRuntimeStore::new(),
    ));
    let continuations = ContinuationOwnerService::new(
        inbox.clone(),
        Arc::new(meerkat::SessionAddressResolver),
        Arc::clone(&realm.machine),
    );
    continuations
        .submit_host_original(&owner, delivery, &record, 1)
        .await
        .expect("the record is a consistency check at submit");

    let bindings = Arc::new(meerkat::ContinuationHostBindings::default());
    assert_eq!(
        bindings
            .host_original_readiness(&realm.machine, "app.ingest", &owner)
            .await,
        HostOriginalReadiness::Unbound,
        "the stock composition binds no continuation services"
    );
    let lock_dir = root.path().join("hosting");
    let domain = meerkat_core::session_hosting::HostingPaths {
        hosting_lock_dir: lock_dir.clone(),
        cold_delivery_lock: lock_dir.join("cold-delivery.lock"),
        database: None,
    }
    .domain_ref();
    let host = meerkat::surface::SessionServiceDeliveryHost::new(
        &realm.service,
        &realm.machine,
        meerkat::DetachedJobService::new(Arc::new(meerkat::MemoryDetachedJobStore::new())),
        None,
    )
    .with_continuation_bindings(Arc::clone(&bindings))
    .with_consent_notices(Arc::new(meerkat::ConsentNoticeProjector::new(
        Arc::new(meerkat_core::ApprovalService::new()),
        domain,
        inbox.clone(),
        &realm.machine,
    )));
    let handle =
        meerkat::RuntimeDeliveryOwner::new(Arc::new(meerkat::MemoryDetachedJobStore::new()), inbox)
            .with_source_changes(bindings.subscribe_source_changes())
            .arm(Arc::new(host))
            .expect("arm the stock delivery owner");
    let mut passes = handle.subscribe_passes();
    let key = ContinuationKey::new("ingest:observation-1").expect("key");
    let drained = tokio::time::timeout(
        WAIT,
        passes.wait_for(|pass| pass.refused > 0 || !pass.blocked_runtimes.is_empty()),
    )
    .await
    .expect("the arming reconcile drained the observation")
    .expect("owner pass channel")
    .clone();
    assert_eq!(
        drained.refused, 0,
        "pending before the host binds, never refused: {:?}",
        drained.failures
    );
    assert!(matches!(
        continuations
            .continuation_status(&owner, &key)
            .await
            .expect("status"),
        ContinuationStatus::Pending { .. }
    ));

    // The host binds its services: a source that holds the observation
    // exactly but, as the stock composition, offers no binder.
    let _binding = bindings
        .bind(Arc::new(meerkat::SessionAddressResolver), Arc::new(source))
        .expect("bind the host's continuation services");
    assert_eq!(
        bindings
            .host_original_readiness(&realm.machine, "app.ingest", &owner)
            .await,
        HostOriginalReadiness::NotOffered
    );
    let status = tokio::time::timeout(WAIT, async {
        loop {
            let status = continuations
                .continuation_status(&owner, &key)
                .await
                .expect("status");
            if matches!(
                status,
                ContinuationStatus::Applied { .. } | ContinuationStatus::Refused { .. }
            ) {
                return status;
            }
            passes.changed().await.expect("owner pass channel");
        }
    })
    .await
    .unwrap_or_else(|_| panic!("settled; last pass {:?}", passes.borrow().clone()));
    assert!(
        matches!(
            status,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::NoAdmissibleWorkBinding,
                ..
            }
        ),
        "{status:?}"
    );
    assert!(
        realm
            .machine
            .list_active_inputs(&session.session_id)
            .await
            .expect("active inputs")
            .is_empty(),
        "nothing was admitted"
    );
    assert!(model.requests().is_empty(), "nothing ran");
    drop(continuations);
    drop(handle);
    realm.close(vec![session]).await;
}

// ---------------------------------------------------------------------------
// Retained resume
// ---------------------------------------------------------------------------

/// The stable name a trusted host registers its producer tool bundle under.
const PRODUCER: &str = "producer";
const DISPATCH_JOB: &str = "dispatch_job";
const DISPATCHED: &str = "job dispatched";
/// The host namespace of the producer's committed jobs.
const JOBS: &str = "app.jobs";
/// The answer of a resumed run.
const RESUMED: &str = "resumed after the job";
/// The answer of a later prompt in the same session.
const LATER: &str = "a later answer";

/// A host's producer tool bundle: its one operation dispatches a job that
/// outlives the call and retains the work of the run that dispatched it, as
/// fork_off retains it, from the call's dispatch context.
#[derive(Default)]
struct Producer {
    retained: Mutex<Vec<RetainedWorkIdentity>>,
}

impl Producer {
    /// The work the latest dispatching run retained.
    fn retained(&self) -> RetainedWorkIdentity {
        self.retained
            .lock()
            .expect("retained")
            .last()
            .cloned()
            .expect("a governed run dispatched a job and retained its work")
    }
}

#[async_trait]
impl meerkat_core::AgentToolDispatcher for Producer {
    fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
        [Arc::new(meerkat_core::ToolDef::new(
            DISPATCH_JOB,
            "dispatch a job of the producer",
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
        ))]
        .into()
    }

    /// Without its dispatch context a call names no run to retain.
    async fn dispatch(
        &self,
        call: meerkat_core::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        Ok(meerkat_core::ToolDispatchOutcome::sync_result(
            ToolResult::new(call.id.to_string(), "no run to retain".to_string(), true),
        ))
    }

    async fn dispatch_with_context(
        &self,
        call: meerkat_core::ToolCallView<'_>,
        context: &meerkat_core::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let Some(work) = context.retained_work() else {
            return self.dispatch(call).await;
        };
        self.retained.lock().expect("retained").push(work.clone());
        Ok(meerkat_core::ToolDispatchOutcome::sync_result(
            ToolResult::new(call.id.to_string(), DISPATCHED.to_string(), false),
        ))
    }
}

/// The producer, registered by the trusted host under its stable name.
fn registered_producer(producer: &Arc<Producer>) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
    Arc::new(meerkat_core::RegisteredToolBundleDispatcher::new(
        PRODUCER,
        Arc::clone(producer) as Arc<dyn meerkat_core::AgentToolDispatcher>,
    ))
}

/// [`provision`], with the operator's grant of the producer's dispatch to
/// the default agent.
async fn provision_producer(root: &Path, log: &Path, controller_account: &str) {
    provision(root, log, controller_account).await;
    let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
    grant_stock_agent(
        root,
        REALM,
        &principals,
        &StockGrantRequest {
            agent: DEFAULT_STOCK_AGENT.to_string(),
            target: StockGrantTarget::ToolBundleOperation {
                bundle: PRODUCER.to_string(),
                operation: DISPATCH_JOB.to_string(),
            },
            expires_in_ms: None,
        },
    )
    .await
    .expect("the operator grants the producer's dispatch");
}

/// The script of a session whose first prompt dispatches a job and
/// finishes, followed by `then`.
fn dispatching_script(then: &[&'static str]) -> Vec<Step> {
    let mut script = vec![
        Step::Call {
            id: "dispatch",
            name: DISPATCH_JOB,
            args: json!({}),
        },
        Step::Finish(FINAL),
    ];
    script.extend(then.iter().copied().map(Step::Finish));
    script
}

/// The operator's prompt through `bind_prompt` and the ordinary accept, run
/// to its completion while its original is still the ledger's candidate:
/// the returned pending original is neither admitted nor withdrawn yet.
async fn prompt_with_pending_original(
    realm: &StockRealm,
    session: &StockSession,
    text: &str,
) -> meerkat::governed_realm::stock::originals::PendingOriginal {
    let (input, pending) = realm
        .stock
        .bind_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new(text, None)),
            session.controller.clone(),
        )
        .await
        .expect("the operator's prompt is bound");
    let (_, completion) = realm
        .machine
        .accept_input_with_completion(&session.session_id, input)
        .await
        .expect("native admission");
    let outcome = tokio::time::timeout(WAIT, completion.expect("completion waiter").wait())
        .await
        .expect("the governed run settles")
        .expect("the live waiter releases the result to the current destination");
    assert!(
        matches!(outcome, CompletionOutcome::Completed(_)),
        "{outcome:?}"
    );
    pending
}

/// Wait within WAIT for `input`'s terminal completion in `session`.
async fn terminal_of(
    realm: &StockRealm,
    session: &StockSession,
    input: &meerkat_core::InputId,
    what: &str,
) -> CompletionOutcome {
    let mut last = None;
    let waited = tokio::time::timeout(WAIT, async {
        loop {
            match realm
                .machine
                .input_terminal_completion(&session.session_id, input)
                .await
            {
                Ok(Some(outcome)) => return outcome,
                other => {
                    last = Some(format!("{other:?}"));
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    })
    .await;
    waited.unwrap_or_else(|_| panic!("{what}: no terminal within {WAIT:?}; last read {last:?}"))
}

/// A host's committed record of its producer's jobs: each job's owner
/// session, the work its dispatching run retained and its result, in the
/// host's own namespace.
#[derive(Default)]
struct HostJobs {
    jobs: Mutex<HashMap<String, RetainedJobFacts>>,
}

impl HostJobs {
    /// Commit job `job`, owed to `session`, for the retained `work`.
    fn commit(&self, job: &str, session: &SessionId, work: &RetainedWorkIdentity) {
        self.jobs.lock().expect("jobs").insert(
            job.to_string(),
            RetainedJobFacts {
                owner_session_id: session.clone(),
                retained_work: Some(work.clone()),
                result_digest: job_digest(job),
            },
        );
    }
}

#[async_trait]
impl RetainedJobSource for HostJobs {
    async fn retained_job(
        &self,
        producer: &ContinuationProducer,
        job_id: &str,
    ) -> RetainedJobLookup {
        if *producer != jobs_producer() {
            return RetainedJobLookup::Absent;
        }
        let facts = self.jobs.lock().expect("jobs").get(job_id).cloned();
        match facts {
            Some(facts) => RetainedJobLookup::Found(facts),
            None => RetainedJobLookup::Absent,
        }
    }
}

fn jobs_producer() -> ContinuationProducer {
    ContinuationProducer::Host {
        namespace: JOBS.to_string(),
    }
}

fn job_digest(job: &str) -> String {
    format!("sha256:{job}")
}

fn session_owner(session: &SessionId) -> ContinuationOwner {
    ContinuationOwner::Session {
        session_id: session.clone(),
    }
}

/// Commit the completion of the host's job `job`, read from its committed
/// record, as a continuation owed to `session`.
async fn submit_job(
    continuations: &ContinuationOwnerService,
    jobs: &HostJobs,
    session: &SessionId,
    job: &str,
) -> ContinuationKey {
    let record = RetainedJobRecord::from_owner(jobs, jobs_producer(), job)
        .await
        .expect("the host's job record reads")
        .expect("the host committed the job");
    let key = ContinuationKey::new(format!("jobs:{job}")).expect("key");
    continuations
        .submit_retained_completion(
            &session_owner(session),
            ContinuationDelivery {
                key: key.clone(),
                result: ContinuationResultRef {
                    producer: jobs_producer(),
                    producer_id: job.to_string(),
                    result_digest: job_digest(job),
                    summary: None,
                },
                body: "the job finished".into(),
                handling: ContinuationHandling::Queue,
            },
            &record,
            1,
        )
        .await
        .expect("the job's completion is committed");
    key
}

/// The hosting domain the host's consent notice scopes name, under `root`.
fn hosting_domain(root: &Path) -> HostingDomainRef {
    let lock_dir = root.join("hosting");
    meerkat_core::session_hosting::HostingPaths {
        hosting_lock_dir: lock_dir.clone(),
        cold_delivery_lock: lock_dir.join("cold-delivery.lock"),
        database: None,
    }
    .domain_ref()
}

/// The continuation key of `approval_id`'s `transition` notice.
fn consent_key(approval_id: &ApprovalId, transition: ApprovalConsentTransition) -> ContinuationKey {
    ContinuationKey::new(format!(
        "consent:{}",
        consent_delivery_job_id(approval_id, transition)
    ))
    .expect("key")
}

/// Where `approval_id`'s `transition` notice stands, as its owner holds it.
fn notice_state(
    approvals: &ApprovalService,
    approval_id: &ApprovalId,
    transition: ApprovalConsentTransition,
) -> Option<ApprovalConsentDeliveryState> {
    approvals
        .get(approval_id)
        .expect("approval row")
        .consent
        .and_then(|consent| {
            consent
                .delivery(transition)
                .map(|delivery| delivery.state.clone())
        })
}

fn consent_custody(
    approvals: &ApprovalService,
    approval_id: &ApprovalId,
) -> Option<ApprovalConsentCustody> {
    approvals
        .get(approval_id)
        .expect("approval row")
        .consent
        .and_then(|consent| consent.custody)
}

fn withdrawal_reason(
    approvals: &ApprovalService,
    approval_id: &ApprovalId,
) -> Option<ApprovalConsentWithdrawalReason> {
    approvals
        .get(approval_id)
        .expect("approval row")
        .consent
        .and_then(|consent| consent.withdrawal)
        .map(|withdrawal| withdrawal.reason)
}

/// Whether a continuation is settled: admitted (and acknowledged) or
/// refused for good.
fn settled(status: &ContinuationStatus) -> bool {
    matches!(
        status,
        ContinuationStatus::Applied { .. } | ContinuationStatus::Refused { .. }
    )
}

/// A trusted host's delivery composition over a stock realm: the
/// continuation key ledger on an inbox of its own, its continuation bindings
/// (the job source it binds, and the wake its custody changes announce) and,
/// when it projects consent notices, the notice projector of one approval
/// owner, with the delivery owner armed over them.
struct HostDelivery {
    continuations: ContinuationOwnerService,
    bindings: Arc<ContinuationHostBindings>,
    passes: tokio::sync::watch::Receiver<RuntimeDeliveryPass>,
    _owner: RuntimeDeliveryOwnerHandle,
}

impl HostDelivery {
    /// Arm the host's delivery owner over `realm`; with `consent`, it also
    /// projects the notices that approval owner owes to its domain's
    /// sessions.
    fn arm(realm: &StockRealm, consent: Option<(Arc<ApprovalService>, HostingDomainRef)>) -> Self {
        let inbox = meerkat_runtime::RuntimeDeliveryInbox::new(Arc::new(
            meerkat_runtime::InMemoryRuntimeStore::new(),
        ));
        let continuations = ContinuationOwnerService::new(
            inbox.clone(),
            Arc::new(SessionAddressResolver),
            Arc::clone(&realm.machine),
        );
        let bindings = Arc::new(ContinuationHostBindings::default());
        let mut host = SessionServiceDeliveryHost::new(
            &realm.service,
            &realm.machine,
            DetachedJobService::new(Arc::new(MemoryDetachedJobStore::new())),
            None,
        )
        .with_continuation_bindings(Arc::clone(&bindings));
        if let Some((approvals, domain)) = consent {
            host = host.with_consent_notices(Arc::new(ConsentNoticeProjector::new(
                approvals,
                domain,
                inbox.clone(),
                &realm.machine,
            )));
        }
        let owner = RuntimeDeliveryOwner::new(Arc::new(MemoryDetachedJobStore::new()), inbox)
            .with_attachment_commits(realm.machine.subscribe_attachment_commits())
            .with_run_settlements(realm.machine.subscribe_run_settlements())
            .with_source_changes(bindings.subscribe_source_changes())
            .arm(Arc::new(host))
            .expect("arm the host's delivery owner");
        let passes = owner.subscribe_passes();
        Self {
            continuations,
            bindings,
            passes,
            _owner: owner,
        }
    }

    /// Wait within WAIT until the continuation `key` owed to `session` reads
    /// as `until` does; past it, fail with its last status and the owner's
    /// last pass.
    async fn status_until(
        &mut self,
        session: &SessionId,
        key: &ContinuationKey,
        what: &str,
        until: impl Fn(&ContinuationStatus) -> bool,
    ) -> ContinuationStatus {
        let owner = session_owner(session);
        let continuations = &self.continuations;
        let passes = &mut self.passes;
        let waited = tokio::time::timeout(WAIT, async {
            loop {
                let status = continuations
                    .continuation_status(&owner, key)
                    .await
                    .expect("continuation status");
                if until(&status) {
                    return status;
                }
                passes.changed().await.expect("owner pass channel");
            }
        })
        .await;
        if let Ok(status) = waited {
            return status;
        }
        let last = self.continuations.continuation_status(&owner, key).await;
        panic!(
            "{what}: not within {WAIT:?}; last status {last:?}; last pass {:?}",
            self.passes.borrow().clone()
        )
    }

    /// Wait within WAIT for a pass of the owner that `matches`; past it, fail
    /// with the last pass.
    async fn pass_until(
        &mut self,
        what: &str,
        matches: impl FnMut(&RuntimeDeliveryPass) -> bool,
    ) -> RuntimeDeliveryPass {
        let waited = tokio::time::timeout(WAIT, self.passes.wait_for(matches))
            .await
            .map(|pass| pass.expect("owner pass channel").clone());
        waited.unwrap_or_else(|_| {
            panic!(
                "{what}: no such pass within {WAIT:?}; last pass {:?}",
                self.passes.borrow().clone()
            )
        })
    }

    /// Wait within WAIT until `approval_id`'s `transition` notice is no
    /// longer owed by `approvals`, reading it again after each pass; past it,
    /// fail with its state and the last pass.
    async fn receipt_until(
        &mut self,
        approvals: &ApprovalService,
        approval_id: &ApprovalId,
        transition: ApprovalConsentTransition,
        what: &str,
    ) -> ApprovalConsentDeliveryState {
        let passes = &mut self.passes;
        let waited = tokio::time::timeout(WAIT, async {
            loop {
                match notice_state(approvals, approval_id, transition) {
                    Some(ApprovalConsentDeliveryState::Owed) | None => {}
                    Some(state) => return state,
                }
                passes.changed().await.expect("owner pass channel");
            }
        })
        .await;
        waited.unwrap_or_else(|_| {
            panic!(
                "{what}: not within {WAIT:?}; the notice is {:?}; last pass {:?}",
                notice_state(approvals, approval_id, transition),
                self.passes.borrow().clone()
            )
        })
    }
}

/// The stock realm's consent continuation. Consent of a run of the
/// operator's, approved and parked at that run's close, owes its approved
/// notice to the session. On the stock composition the notice is admitted
/// once, as a resume of exactly that run's retained work, through the
/// composition's own owners: the run's original still held in the ledger,
/// the stock requester rule, the grants and the session's pinned
/// controller. Its receipt names that input, the resumed run runs, and the
/// parked consent moves into a run staged with that input and is spent
/// there once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stock_consent_notice_resumes_its_parked_run_once() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-consent-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-consent-resume", dispatching_script(&[RESUMED]));
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let (original, text) = realm
        .prompt(&session, "Dispatch the job")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL);
    let dispatched = model.feedback(1, "dispatch");
    assert!(!dispatched.is_error, "{}", dispatched.text_content());
    let work = producer.retained();
    assert_eq!(
        work.contributors()
            .iter()
            .map(|contributor| contributor.input_id.clone())
            .collect::<Vec<_>>(),
        vec![original],
        "the run's retained work names exactly its original"
    );

    let approvals = Arc::new(ApprovalService::new());
    let domain = hosting_domain(root.path());
    let consent = ParkedRoutedConsent::park(
        &approvals,
        ApprovalConsentScope {
            domain: domain.clone(),
            session_id: session.session_id.clone(),
        },
        work,
    )
    .await
    .expect("consent of the run's work, approved and parked at its close");
    let approval_id = consent.approval_id().clone();
    let approved = ApprovalConsentTransition::Approved;

    let mut delivery = HostDelivery::arm(&realm, Some((Arc::clone(&approvals), domain)));
    let status = delivery
        .status_until(
            &session.session_id,
            &consent_key(&approval_id, approved),
            "the approved notice is admitted on the stock composition",
            |status| {
                settled(status)
                    || matches!(
                        status,
                        ContinuationStatus::Pending {
                            admitted: Some(_),
                            ..
                        }
                    )
            },
        )
        .await;
    let notice_input = match status {
        ContinuationStatus::Applied {
            session: admitted,
            input,
            ..
        }
        | ContinuationStatus::Pending {
            admitted: Some((admitted, input)),
            ..
        } => {
            assert_eq!(admitted, session.session_id);
            input
        }
        other => panic!("the approved notice was not admitted: {other:?}"),
    };
    assert_eq!(
        delivery
            .receipt_until(&approvals, &approval_id, approved, "the notice's receipt")
            .await,
        ApprovalConsentDeliveryState::Admitted {
            session_id: session.session_id.clone(),
            input_id: notice_input.to_string(),
        },
        "the receipt names the admitted notice input"
    );
    let resumed = terminal_of(&realm, &session, &notice_input, "the resumed run").await;
    assert!(
        matches!(&resumed, CompletionOutcome::Completed(result) if result.text == RESUMED),
        "{resumed:?}"
    );

    let run = consent.open_resumed_run(std::slice::from_ref(&notice_input));
    assert_eq!(
        consent_custody(&approvals, &approval_id),
        Some(ApprovalConsentCustody::Transferred {
            input_id: notice_input.to_string(),
        }),
        "the consent moved into the run staged with its receipt's input"
    );
    assert_eq!(consent.spend_in(&run), Ok(()), "spent in the resumed run");
    assert_eq!(
        consent
            .notices()
            .iter()
            .filter(|kind| **kind == ConsentNoticeKind::Used)
            .count(),
        1,
        "used once"
    );
    assert_eq!(
        model.requests().len(),
        3,
        "the original's two model requests and the resumed run's one"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// A resume whose original the stock ledger does not hold, as after a
/// restart (the ledger is process memory and a new process's holds
/// nothing), is refused for good. Consent parked for that run owes an
/// approved notice the stock composition settles as refused
/// (`AuthorityDenied`): its receipt is `Failed`, the parked consent is
/// withdrawn, and nothing runs. Without a retained-resume owner the notice
/// stayed owed forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_consent_notice_for_work_the_ledger_does_not_hold_fails_visibly() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-unheld-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-unheld-resume", dispatching_script(&[]));
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    // The run completes while its original is still the ledger's candidate;
    // the candidate is then withdrawn, so the ledger no longer holds the
    // original, as a new process's ledger holds nothing.
    let pending = prompt_with_pending_original(&realm, &session, "Dispatch the job").await;
    drop(pending);
    let work = producer.retained();

    let approvals = Arc::new(ApprovalService::new());
    let domain = hosting_domain(root.path());
    let consent = ParkedRoutedConsent::park(
        &approvals,
        ApprovalConsentScope {
            domain: domain.clone(),
            session_id: session.session_id.clone(),
        },
        work,
    )
    .await
    .expect("consent of the run's work, approved and parked at its close");
    let approval_id = consent.approval_id().clone();
    let approved = ApprovalConsentTransition::Approved;

    let mut delivery = HostDelivery::arm(&realm, Some((Arc::clone(&approvals), domain)));
    let status = delivery
        .status_until(
            &session.session_id,
            &consent_key(&approval_id, approved),
            "the approved notice settles",
            settled,
        )
        .await;
    assert!(
        matches!(
            status,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::AuthorityDenied,
                ..
            }
        ),
        "{status:?}"
    );
    match delivery
        .receipt_until(&approvals, &approval_id, approved, "the notice's receipt")
        .await
    {
        ApprovalConsentDeliveryState::Failed { reason } => {
            assert!(reason.contains("AuthorityDenied"), "{reason}");
        }
        other => panic!("the approved notice was not receipted as failed: {other:?}"),
    }
    assert_eq!(
        withdrawal_reason(&approvals, &approval_id),
        Some(ApprovalConsentWithdrawalReason::RunEnded),
        "the undeliverable notice withdrew the parked consent"
    );
    assert_eq!(
        model.requests().len(),
        2,
        "nothing ran for the refused resume"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// A host-authenticated caller's work resumes only while the host still
/// admits that caller. The completion of a job the caller's run dispatched
/// is admitted as a resume of that run while the host's exact-target
/// decision allows the caller; once the host withdraws the caller, a
/// completion of the same run is refused for good (`AuthorityDenied`)
/// before anything runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_withdrawn_callers_resume_is_refused() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-caller-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-caller-resume", dispatching_script(&[RESUMED]));
    let access = HostAccess::answering(Ok(()));
    let realm = open_for_host(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
    )
    .await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let caller = host_caller();
    let (_, text) = realm
        .caller_prompt(&session, "Dispatch the job", &caller)
        .await
        .expect("the allowed caller's input binds");
    assert_eq!(text, FINAL);
    let work = producer.retained();
    let jobs = Arc::new(HostJobs::default());
    jobs.commit("job-1", &session.session_id, &work);
    jobs.commit("job-2", &session.session_id, &work);

    let mut delivery = HostDelivery::arm(&realm, None);
    let _binding = delivery
        .bindings
        .bind(
            Arc::new(SessionAddressResolver),
            Arc::clone(&jobs) as Arc<dyn RetainedJobSource>,
        )
        .expect("bind the host's job source");
    let first = submit_job(&delivery.continuations, &jobs, &session.session_id, "job-1").await;
    let resumed_input = match delivery
        .status_until(
            &session.session_id,
            &first,
            "the resume while the host admits the caller",
            settled,
        )
        .await
    {
        ContinuationStatus::Applied { input, .. } => input,
        other => panic!("the resume was not admitted: {other:?}"),
    };
    let resumed = terminal_of(&realm, &session, &resumed_input, "the resumed run").await;
    assert!(
        matches!(&resumed, CompletionOutcome::Completed(result) if result.text == RESUMED),
        "{resumed:?}"
    );

    access.answer(Err(denied()));
    let second = submit_job(&delivery.continuations, &jobs, &session.session_id, "job-2").await;
    let refused = delivery
        .status_until(
            &session.session_id,
            &second,
            "the resume once the host withdrew the caller",
            settled,
        )
        .await;
    assert!(
        matches!(
            refused,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::AuthorityDenied,
                ..
            }
        ),
        "{refused:?}"
    );
    assert_eq!(
        model.requests().len(),
        3,
        "nothing ran for the refused resume"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// A resume of a run whose original is still the stock ledger's candidate
/// (its admission not settled yet) is not ready, never refused: the row
/// stays pending and its drain names the cause. Once the ledger promotes the
/// candidate and the host announces that custody change, the same
/// completion is admitted as a resume of the run, and the resumed run runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_waits_while_its_original_is_a_pending_candidate() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-pending-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-pending-resume", dispatching_script(&[RESUMED]));
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let pending = prompt_with_pending_original(&realm, &session, "Dispatch the job").await;
    let work = producer.retained();
    let jobs = Arc::new(HostJobs::default());
    jobs.commit("job-1", &session.session_id, &work);

    let mut delivery = HostDelivery::arm(&realm, None);
    let _binding = delivery
        .bindings
        .bind(
            Arc::new(SessionAddressResolver),
            Arc::clone(&jobs) as Arc<dyn RetainedJobSource>,
        )
        .expect("bind the host's job source");
    let key = submit_job(&delivery.continuations, &jobs, &session.session_id, "job-1").await;
    let held = delivery
        .pass_until(
            "a drain holds the resume back while its original's admission is pending",
            |pass| {
                pass.refused > 0
                    || pass
                        .failures
                        .iter()
                        .any(|failure| failure.contains("OriginalAdmissionPending"))
            },
        )
        .await;
    assert_eq!(held.refused, 0, "not ready, never refused: {held:?}");
    let status = delivery
        .continuations
        .continuation_status(&session_owner(&session.session_id), &key)
        .await
        .expect("continuation status");
    assert!(
        matches!(status, ContinuationStatus::Pending { admitted: None, .. }),
        "{status:?}"
    );
    assert_eq!(model.requests().len(), 2, "nothing resumed while pending");

    pending.admit().expect("the ledger promotes the candidate");
    delivery.bindings.source_custody_changed();
    let resumed_input = match delivery
        .status_until(
            &session.session_id,
            &key,
            "the resume once the original is admitted",
            settled,
        )
        .await
    {
        ContinuationStatus::Applied { input, .. } => input,
        other => panic!("the resume was not admitted: {other:?}"),
    };
    let resumed = terminal_of(&realm, &session, &resumed_input, "the resumed run").await;
    assert!(
        matches!(&resumed, CompletionOutcome::Completed(result) if result.text == RESUMED),
        "{resumed:?}"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// On stock, an approval resumes its parked run only while no later
/// governed prompt has moved that session's destination: every binding of
/// a stock session advances its destination's generation, and a resume
/// names the destination its run was admitted under. After a later prompt
/// the approved notice can never be admitted: it is settled as refused
/// (`NoAdmissibleWorkBinding`), its receipt is `Failed`, the parked consent
/// is withdrawn, and the model gets no request for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_consent_notice_after_a_later_prompt_fails_visibly() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-moved-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-moved-resume", dispatching_script(&[LATER]));
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let (_, text) = realm
        .prompt(&session, "Dispatch the job")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL);
    let work = producer.retained();

    let approvals = Arc::new(ApprovalService::new());
    let domain = hosting_domain(root.path());
    let consent = ParkedRoutedConsent::park(
        &approvals,
        ApprovalConsentScope {
            domain: domain.clone(),
            session_id: session.session_id.clone(),
        },
        work,
    )
    .await
    .expect("consent of the run's work, approved and parked at its close");
    let approval_id = consent.approval_id().clone();
    let approved = ApprovalConsentTransition::Approved;

    // A later governed prompt in the same session moves its destination.
    let (_, later) = realm
        .prompt(&session, "Anything else?")
        .await
        .expect("the later prompt is bound");
    assert_eq!(later, LATER);

    let mut delivery = HostDelivery::arm(&realm, Some((Arc::clone(&approvals), domain)));
    let status = delivery
        .status_until(
            &session.session_id,
            &consent_key(&approval_id, approved),
            "the approved notice settles after a later prompt",
            settled,
        )
        .await;
    assert!(
        matches!(
            status,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::NoAdmissibleWorkBinding,
                ..
            }
        ),
        "{status:?}"
    );
    match delivery
        .receipt_until(&approvals, &approval_id, approved, "the notice's receipt")
        .await
    {
        ApprovalConsentDeliveryState::Failed { reason } => {
            assert!(reason.contains("NoAdmissibleWorkBinding"), "{reason}");
        }
        other => panic!("the approved notice was not receipted as failed: {other:?}"),
    }
    assert_eq!(
        withdrawal_reason(&approvals, &approval_id),
        Some(ApprovalConsentWithdrawalReason::RunEnded),
        "the undeliverable notice withdrew the parked consent"
    );
    assert_eq!(
        model.requests().len(),
        3,
        "the model got no request for the notice"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// A controller client of another selection, for a later prompt that is
/// bound and never submitted: it reports its selection and answers no
/// request.
struct OtherController(ControllerModelSelection);

#[async_trait]
impl meerkat_core::AgentLlmClient for OtherController {
    fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
        Some(self.0.clone())
    }
    async fn stream_response(
        &self,
        _: &[Message],
        _: &[Arc<meerkat_core::ToolDef>],
        _: u32,
        _: Option<f32>,
        _: Option<&meerkat_core::ProviderParamsOverride>,
    ) -> Result<meerkat_core::LlmStreamResult, meerkat_core::AgentError> {
        Err(meerkat_core::AgentError::ConfigError(
            "the other controller is never asked".into(),
        ))
    }
    fn provider(&self) -> Provider {
        self.0.provider()
    }
    fn model(&self) -> &str {
        self.0.model()
    }
}

/// Row (v) with the later prompt bound under another controller selection
/// (the host switched the session's model or credential). The session's
/// pin then holds that selection's client and none for the earlier run's,
/// so the resume's owners would answer it not ready on every round. The
/// runtime refuses a resume whose destination its session has since moved
/// before it asks any owner, so the notice still settles: refused
/// (`NoAdmissibleWorkBinding`), its receipt `Failed`, the parked consent
/// withdrawn, and no model request for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_consent_notice_after_a_later_prompt_with_another_controller_fails_visibly() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-switched-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new("controller-switched-resume", dispatching_script(&[]));
    let realm = open_as(root.path(), DEFAULT_STOCK_AGENT, model.clone()).await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let (_, text) = realm
        .prompt(&session, "Dispatch the job")
        .await
        .expect("the operator's prompt is bound");
    assert_eq!(text, FINAL);
    let work = producer.retained();

    let approvals = Arc::new(ApprovalService::new());
    let domain = hosting_domain(root.path());
    let consent = ParkedRoutedConsent::park(
        &approvals,
        ApprovalConsentScope {
            domain: domain.clone(),
            session_id: session.session_id.clone(),
        },
        work,
    )
    .await
    .expect("consent of the run's work, approved and parked at its close");
    let approval_id = consent.approval_id().clone();
    let approved = ApprovalConsentTransition::Approved;

    // A later prompt of the same session is bound with a client of another
    // selection: the binding moves the session's destination and pins that
    // client. It is never submitted.
    let switched = selection("controller-switched-elsewhere");
    let (_later, unsubmitted) = realm
        .stock
        .bind_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new("Anything else?", None)),
            ControllerModelClient::new(switched.clone(), Arc::new(OtherController(switched))),
        )
        .await
        .expect("the later prompt binds under another controller selection");
    drop(unsubmitted);

    let mut delivery = HostDelivery::arm(&realm, Some((Arc::clone(&approvals), domain)));
    let status = delivery
        .status_until(
            &session.session_id,
            &consent_key(&approval_id, approved),
            "the approved notice settles after a later prompt under another controller",
            settled,
        )
        .await;
    assert!(
        matches!(
            status,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::NoAdmissibleWorkBinding,
                ..
            }
        ),
        "{status:?}"
    );
    match delivery
        .receipt_until(&approvals, &approval_id, approved, "the notice's receipt")
        .await
    {
        ApprovalConsentDeliveryState::Failed { reason } => {
            assert!(reason.contains("NoAdmissibleWorkBinding"), "{reason}");
        }
        other => panic!("the approved notice was not receipted as failed: {other:?}"),
    }
    assert_eq!(
        withdrawal_reason(&approvals, &approval_id),
        Some(ApprovalConsentWithdrawalReason::RunEnded),
        "the undeliverable notice withdrew the parked consent"
    );
    assert_eq!(
        model.requests().len(),
        2,
        "the model got no request for the notice"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

/// A host-authenticated caller's work resumes only while the caller's login
/// is current. The completion of a job the caller's run dispatched is
/// admitted as a resume of that run while the login is current; once the
/// login's deadline has passed, a completion of the same run is refused for
/// good (`AuthorityDenied`) before anything runs, though the host still
/// answers that it admits the caller.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_callers_resume_after_its_login_expired_is_refused() {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_producer(root.path(), &log, "controller-expired-login-resume").await;
    let producer = Arc::new(Producer::default());
    let model = ScriptedModel::new(
        "controller-expired-login-resume",
        dispatching_script(&[RESUMED]),
    );
    let access = HostAccess::answering(Ok(()));
    let realm = open_for_host(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
    )
    .await;
    let session = realm
        .session_with(Vec::new(), Some(registered_producer(&producer)))
        .await;
    let caller = host_caller();
    let (_, text) = realm
        .caller_prompt(&session, "Dispatch the job", &caller)
        .await
        .expect("the allowed caller's input binds");
    assert_eq!(text, FINAL);
    let work = producer.retained();
    let jobs = Arc::new(HostJobs::default());
    jobs.commit("job-1", &session.session_id, &work);
    jobs.commit("job-2", &session.session_id, &work);

    let mut delivery = HostDelivery::arm(&realm, None);
    let _binding = delivery
        .bindings
        .bind(
            Arc::new(SessionAddressResolver),
            Arc::clone(&jobs) as Arc<dyn RetainedJobSource>,
        )
        .expect("bind the host's job source");
    let first = submit_job(&delivery.continuations, &jobs, &session.session_id, "job-1").await;
    let resumed_input = match delivery
        .status_until(
            &session.session_id,
            &first,
            "the resume while the caller's login is current",
            settled,
        )
        .await
    {
        ContinuationStatus::Applied { input, .. } => input,
        other => panic!("the resume was not admitted: {other:?}"),
    };
    let resumed = terminal_of(&realm, &session, &resumed_input, "the resumed run").await;
    assert!(
        matches!(&resumed, CompletionOutcome::Completed(result) if result.text == RESUMED),
        "{resumed:?}"
    );

    // The login's deadline has passed; the host's answer is unchanged.
    access.login(StockLoginLifetime::ExpiresAt { unix_ms: 1 });
    let second = submit_job(&delivery.continuations, &jobs, &session.session_id, "job-2").await;
    let refused = delivery
        .status_until(
            &session.session_id,
            &second,
            "the resume once the caller's login expired",
            settled,
        )
        .await;
    assert!(
        matches!(
            refused,
            ContinuationStatus::Refused {
                reason: meerkat_runtime::RuntimeDeliveryRefusalReason::AuthorityDenied,
                ..
            }
        ),
        "{refused:?}"
    );
    assert_eq!(
        model.requests().len(),
        3,
        "nothing ran for the refused resume"
    );
    drop(delivery);
    realm.close(vec![session]).await;
}

// ---------------------------------------------------------------------------
// A model call that cannot be authorized after a tool round
// ---------------------------------------------------------------------------

/// One stored input: its phase, how often it was staged for a run, and its
/// terminal.
type StoredEnd = (InputLifecycleState, u32, Option<InputTerminalOutcome>);

/// `input`'s stored row once it reads a terminal, waited for at most
/// [`WAIT`]: the last reading either way.
async fn stored_end(
    realm: &StockRealm,
    session: &StockSession,
    input: &meerkat_core::InputId,
) -> StoredEnd {
    let settled_by = tokio::time::Instant::now() + WAIT;
    loop {
        let stored = realm
            .machine
            .input_state(&session.session_id, input)
            .await
            .expect("native row query")
            .expect("the admitted input's row");
        let stored = (
            stored.seed.phase,
            stored.seed.attempt_count,
            stored.seed.terminal_outcome.clone(),
        );
        if stored.2.is_some() || tokio::time::Instant::now() >= settled_by {
            return stored;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The session's committed transcript, one label per message after the
/// system prompt, once the strict read serves it: waited for at most
/// [`WAIT`], since that read answers nothing while a run's tail is open.
async fn committed_rows(realm: &StockRealm, session: &StockSession) -> Vec<String> {
    let served_by = tokio::time::Instant::now() + WAIT;
    let stored = loop {
        match realm
            .service
            .load_authoritative_session(&session.session_id)
            .await
        {
            Ok(Some(stored)) => break stored,
            other if tokio::time::Instant::now() >= served_by => panic!(
                "the strict read serves the committed session: {:?}",
                other.map(|stored| stored.map(|stored| stored.messages().len()))
            ),
            _ => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    stored
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::System(_) => None,
            Message::User(user) => Some(format!("user {}", user.text_content())),
            Message::BlockAssistant(assistant) => Some(
                if assistant
                    .blocks
                    .iter()
                    .any(|block| matches!(block, meerkat_core::AssistantBlock::ToolUse { .. }))
                {
                    "assistant tool use".to_string()
                } else {
                    format!("assistant {}", assistant.text_blocks().collect::<String>())
                },
            ),
            Message::ToolResults { .. } => Some("tool results".to_string()),
            Message::SystemNotice(notice) => Some(format!("notice {:?}", notice.kind)),
        })
        .collect()
}

/// The bodies of the notices in the session's committed transcript, in order.
async fn committed_notices(realm: &StockRealm, session: &StockSession) -> Vec<String> {
    realm
        .service
        .load_authoritative_session(&session.session_id)
        .await
        .expect("read the committed session")
        .expect("the session is committed")
        .messages()
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => Some(notice.body.clone().unwrap_or_default()),
            _ => None,
        })
        .collect()
}

/// A trusted host's access becomes unavailable at the model call that
/// follows a tool round, so that call cannot be authorized and the run fails
/// there, with a failure that is no terminal of its turn. The run ends in
/// this process: its caller is told once, terminally, that the run failed,
/// with the cause; the input, staged once, ends with the run; the read that
/// ran is not started again; the transcript keeps the prompt, the call and
/// its result, then the notice the refused model call left and the notice
/// that closes the run; no reload is asked of the session's runtime. Once
/// the host admits its callers again, the same session answers the caller's
/// next prompt from that transcript.
async fn a_model_call_that_cannot_be_authorized_after_a_tool_round(
    backend: RealmBackend,
    account: &'static str,
) {
    let _turn = CONTROLLER_CREDENTIAL.lock().await;
    let root = tempfile::tempdir().expect("state root");
    let log = root.path().join("records.log");
    provision_on(root.path(), &log, account, backend).await;
    let principals = StockPrincipals::for_local_operator(&realm()).expect("local operator");
    grant_stock_agent(
        root.path(),
        REALM,
        &principals,
        &StockGrantRequest {
            agent: DEFAULT_STOCK_AGENT.to_string(),
            target: StockGrantTarget::ToolBundleOperation {
                bundle: LEDGER.to_string(),
                operation: READ_ENTRY.to_string(),
            },
            expires_in_ms: None,
        },
    )
    .await
    .expect("the operator grants the ledger read");

    let ledger = Arc::new(Ledger::default());
    let access = HostAccess::answering(Ok(()));
    let model = ScriptedModel::behind_a_host_that_fails_after_a_round(account, Arc::clone(&access));
    let realm = open_for_host_on(
        root.path(),
        model.clone(),
        host_ingress(),
        Arc::clone(&access) as Arc<dyn StockCallerAccess>,
        backend,
    )
    .await;
    let session = realm
        .session_with(Vec::new(), Some(registered_ledger(&ledger)))
        .await;
    let caller = host_caller();
    let (input, pending) = realm
        .stock
        .bind_caller_prompt(
            &realm.machine,
            &session.session_id,
            Input::Prompt(PromptInput::new("Read entry-3", None)),
            session.controller.clone(),
            &caller,
        )
        .await
        .expect("the caller's input binds");
    let input_id = input.id().clone();
    let (_, completion) = realm
        .machine
        .accept_input_with_completion(&session.session_id, input)
        .await
        .expect("native admission");
    pending.admit().expect("the original is held as admitted");
    let answer = tokio::time::timeout(WAIT, completion.expect("completion waiter").wait())
        .await
        .expect("the failed run's caller is answered");
    // From here on the host admits its callers again.
    access.answer(Ok(()));
    assert!(
        matches!(
            &answer,
            Ok(CompletionOutcome::AbandonedWithError { reason, error })
                if error.kind == meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure
                    && error.terminal
                    && reason.contains("operation authorization unavailable")
        ),
        "the run's caller is told once, terminally, that its run failed, with the cause: \
         {answer:?}"
    );
    // Read once the input is terminal: after anything the runtime does for
    // the failure.
    let stored = stored_end(&realm, &session, &input_id).await;
    assert_eq!(
        (ledger.calls(), model.requests().len()),
        (vec![READ_ENTRY.to_string()], 1),
        "the read that ran is not started again and the model is not asked for it again"
    );
    assert_eq!(
        stored,
        (
            InputLifecycleState::Abandoned,
            1,
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::ResumedRunFailed,
            }),
        ),
        "the run's input was staged once and ends with the run"
    );
    let refused = model.refused();
    assert!(
        !refused.is_empty()
            && refused
                .iter()
                .all(|error| error.contains("operation authorization unavailable")),
        "the model call after the round was refused its authorization: {refused:?}"
    );
    assert_eq!(
        committed_rows(&realm, &session).await,
        vec![
            "user Read entry-3".to_string(),
            "assistant tool use".to_string(),
            "tool results".to_string(),
            "notice Generic".to_string(),
            "notice Generic".to_string(),
        ],
        "the transcript keeps the prompt, the call and its result, and two notices follow them"
    );
    let notices = committed_notices(&realm, &session).await;
    assert!(
        matches!(notices.as_slice(), [refused, closed]
            if refused.contains("Current authority for the requested operation could not be obtained")
                && closed.contains("closed the run as InterruptedByRecovery")
                && closed.contains("did not requeue its input")),
        "the first notice is the one the refused model call left, and the second says that the \
         run was closed as interrupted and its input not queued again: {notices:?}"
    );
    assert_eq!(
        realm
            .machine
            .durability_reload_required(&session.session_id)
            .await
            .map(|required| format!("{} / {}", required.operation, required.reason)),
        None,
        "no reload is asked of the session's runtime"
    );
    assert!(
        matches!(
            realm.machine.runtime_state(&session.session_id).await,
            Ok(meerkat_runtime::RuntimeState::Attached | meerkat_runtime::RuntimeState::Idle)
        ),
        "the session's runtime keeps serving: {:?}",
        realm.machine.runtime_state(&session.session_id).await
    );

    let (_, text) = realm
        .caller_prompt(&session, "What did entry-3 hold?", &caller)
        .await
        .expect("the caller's next input binds");
    assert_eq!(text, AFTER_THE_READ);
    let requests = model.requests();
    assert_eq!(
        (ledger.calls().len(), requests.len()),
        (1, 2),
        "the next prompt is answered by one model call and starts no read"
    );
    assert!(
        requests[1]
            .iter()
            .any(|message| matches!(message, Message::ToolResults { .. })),
        "the next prompt's model call is shown the read's result"
    );
    assert_eq!(
        committed_rows(&realm, &session).await.len(),
        7,
        "after the closed run the transcript holds the next prompt and its answer"
    );
    realm.close(vec![session]).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_model_call_that_cannot_be_authorized_after_a_tool_round_ends_its_run_sqlite() {
    a_model_call_that_cannot_be_authorized_after_a_tool_round(
        RealmBackend::Sqlite,
        "controller-refused-after-a-round-sqlite",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_model_call_that_cannot_be_authorized_after_a_tool_round_ends_its_run_jsonl() {
    a_model_call_that_cannot_be_authorized_after_a_tool_round(
        RealmBackend::Jsonl,
        "controller-refused-after-a-round-jsonl",
    )
    .await;
}
