//! A job end's wake for an AUTHORIZED starter in a governed realm.
//!
//! `job_end_wake_authority.rs` shows that a governed runtime refuses the
//! wake's bare continuation, and that the stock governed realm has no starter
//! at all (it refuses the builtin shell). These rows run where an authorized
//! starter exists: a realm governed with the HOST's own owners
//! (`RealmGovernance::Governed`), whose operation owner permits the agent's
//! own `shell` and `shell_job_status` calls. The rig is the product's own
//! composition: the realm's restored grant owner, the scoped original
//! composition (the host's custody of originals, its invocation policy, a
//! required scoped destination), the persistent runtime-backed service, the
//! real shell tool and runner. Every prompt is bound with
//! `bind_scoped_original`; the stand-in controller answers only requests
//! that pass their native controller authorization.
//!
//! The authority a job end's turn may run under is the starter's own
//! retained work: the run that started the job, resumed with custody the
//! runtime mints from its own rows and the host authenticates against its
//! current rules (the host's retained-resume check, installed here). A wake
//! never borrows another turn's authority and never fabricates one.
//!
//! The turn needs the host's delivery owner: the low-level runtime-backed
//! composition arms none, so the rig arms one over the realm's own delivery
//! inbox, as a stock host does. A host that arms none gets no job-end turn
//! for a governed starter.
//!
//! What the rows show:
//! - an authorized starter's background job ends while it is idle: ONE
//!   governed turn starts, under a retained resume the host was asked for,
//!   with the job's durable record in its first request; the turn's own tool
//!   call is authorized by the host's operation owner like any other;
//! - the host withdrew the starter's work between the start and the end:
//!   the host is asked and denies, no turn; the job's notice rides the next
//!   governed prompt;
//! - the session's destination was superseded between the start and the
//!   end: the runtime refuses before any owner is asked, no turn; the notice
//!   rides the next governed prompt;
//! - a chain of such turns stops at eight: the ninth end is not handed over
//!   and rides the next governed prompt, which lets a job end start a turn
//!   again;
//! - an end committed before a restart (the first life arms no delivery
//!   owner, so nothing drains it) is refused for good in the next life,
//!   whose registration did not start the job: no turn, the host is not
//!   asked, and the notice rides the next governed prompt once the session's
//!   shell is used.
#![cfg(all(
    feature = "session-store",
    feature = "local-authorization",
    feature = "mcp",
    unix
))]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::disallowed_methods
)]

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use meerkat::governed_realm::{
    GovernedRealmBootstrap, RealmGovernance, open_governed_realm_persistence_with_provider,
};
use meerkat::surface::{
    PersistentRuntimeExecutor, SessionServiceDeliveryHost, build_runtime_backed_service,
};
use meerkat::{
    AgentFactory, ContinuationKey, ContinuationOwner, ContinuationOwnerService, DetachedJobService,
    DiskStorageProvider, FactoryAgentBuilder, PersistentSessionService, RuntimeDeliveryOwner,
    RuntimeDeliveryOwnerHandle, RuntimeDeliveryPass, SessionAddressResolver,
};
use meerkat_authorization::clock::HostAuthorizationClock;
use meerkat_authorization::grant_policy::{
    AdmittedWorkPolicyOwner, ControllerAdmissionAllowance, OperationPolicyOwner, WorkOwnerAllowance,
};
use meerkat_authorization::grants::{
    FileGrantOwnerStore, GrantLogFence, LocalGrantAuthority, LocalGrantConfiguration,
};
use meerkat_authorization::policy::{
    LocalOperationValues, LocalPolicyAllowance, LocalPolicyPurpose,
};
use meerkat_authorization::publication::LocalAuthorizationPublication;
use meerkat_authorization_contracts::constraints::{
    ActionRef, AudienceRef, DomainRestriction, ExactRestriction, ExecutionRestrictions,
    ProcessorRef, ResourceDomain,
};
use meerkat_authorization_contracts::evidence::{
    EvidenceDigest, EvidenceId, HistoricalEvidenceRef,
};
use meerkat_authorization_contracts::protocol::ContractRequirements;
use meerkat_authorization_contracts::resource::ResourceRef;
use meerkat_authorization_contracts::work_association::{
    GrantLineageRef, InputAuthorityAssociation, InputAuthorityAssociationCandidate,
    NativeWorkTarget, OriginalWorkRef, QualifiedIngressNamespace, WorkAuthorityBasis,
};
use meerkat_core::authorization::{
    AuthorizationOperation, ControllerReadinessFailure, ModelAuthorizationFacts,
    ModelAuthorizationUse, OperationObservedOutcome, OperationRefusalKind, OperationRefused,
    PreparedAuthorizationBinding, ToolAuthorizationTarget,
};
use meerkat_core::connection::{AuthCredentialIdentity, RealmId};
use meerkat_core::service::{
    CreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy, SessionBuildOptions,
    SessionService,
};
use meerkat_core::types::SystemNoticeBlock;
use meerkat_core::{
    Config, ControllerModelClient, ControllerModelSelection, Message, PrincipalKind, PrincipalRef,
    Provider, Session, SessionId, SessionLlmIdentity, StopReason, ToolResult, TrustDomainId,
};
use meerkat_llm_core::{
    LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest, LlmStream, PreparedLlmRequest,
};
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::identifiers::{IdempotencyKey, LogicalRuntimeId};
use meerkat_runtime::input::{Input, PromptInput};
use meerkat_runtime::input_authority::{NativeAdmissionError, NativeIngressContext};
use meerkat_runtime::meerkat_machine::{
    AuthenticatedOriginal, AuthenticatedOriginalSource, MeerkatMachine, NativeRetainedResumeCheck,
    OriginalDisposition, RetainedCustody, ScopedInvocation, ScopedMandateOwner,
    bind_scoped_original,
};
use meerkat_runtime::retained_work::RetainedResumeError;
use meerkat_store::{RealmBackend, RealmPaths};
use serde_json::{Value, json};

/// A turn the host asks for must return within this.
const TURN_BOUND: Duration = Duration::from_secs(30);
/// A job's end must show (a new model request) within this.
const JOB_END_BOUND: Duration = Duration::from_secs(20);
/// How long a row keeps watching after the thing it waited for, and how long
/// it watches for a turn that must not start.
const QUIET_WINDOW: Duration = Duration::from_secs(4);
/// The period of a row's reads of its own counters and marker files.
const SAMPLE: Duration = Duration::from_millis(20);
/// The most characters of one text a row prints.
const PRINTED_CHARS: usize = 600;
/// The name a row keeps for the end of a session event channel.
const CHANNEL_ENDED: &str = "(the event channel ended)";

const REALM: &str = "governed-host-job-end";
const MODEL: &str = "claude-sonnet-4-5";
const ENDPOINT: &str = "https://governed-host-job-end.invalid/messages";
/// The tools the host's operation owner permits the agent.
const PERMITTED_TOOLS: [&str; 2] = ["shell", "shell_job_status"];
/// The job the chain row's stand-in starts from a durable record. It
/// outlasts the turn that starts it, so its end finds the agent idle.
const CHAINED_JOB: &str = "sleep 0.4; printf chained";

type JobEndStatus = meerkat_core::event::BackgroundJobTerminalStatus;

fn clip(text: &str) -> String {
    let mut clipped: String = text.chars().take(PRINTED_CHARS).collect();
    if text.chars().count() > PRINTED_CHARS {
        clipped.push_str(" ...(clipped)");
    }
    clipped
}

fn id(value: &str) -> EvidenceId {
    EvidenceId::new(value).expect("bounded fixture identifier")
}

fn principal(value: &str) -> PrincipalRef {
    PrincipalRef::in_domain(
        PrincipalKind::ServiceAccount,
        value,
        TrustDomainId::new("governed-host-job-end").expect("domain"),
    )
    .expect("qualified fixture principal")
}

fn denied() -> OperationRefused {
    OperationRefused::new(OperationRefusalKind::Denied)
}

fn evidence(value: &str) -> HistoricalEvidenceRef {
    HistoricalEvidenceRef {
        resource: ResourceRef {
            domain: ResourceDomain {
                authority: principal("ingress"),
                namespace: "observations".into(),
            },
            resource_id: value.into(),
        },
        revision: id("observation-1"),
        digest: EvidenceDigest::from_array([1; 32]),
    }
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

fn credential() -> AuthCredentialIdentity {
    serde_json::from_value(json!({"realm": REALM, "account": "stand-in-controller"}))
        .expect("nonsecret identity of the stand-in transport")
}

fn selection() -> ControllerModelSelection {
    ControllerModelSelection::new(
        identity(),
        credential(),
        "scripted-profile".into(),
        "scripted-transport".into(),
    )
}

fn model_facts() -> ModelAuthorizationFacts {
    ModelAuthorizationFacts {
        identity: Arc::new(identity()),
        wire_model: MODEL.into(),
        hosted_capabilities: Arc::from([]),
        backend_profile_id: Some("scripted-profile".into()),
        backend_kind: "scripted-transport".into(),
        endpoint: ENDPOINT.into(),
        credential: Some(credential()),
        usage: ModelAuthorizationUse::ControllerInference,
        live_channel: None,
    }
}

fn action(value: &str) -> ActionRef {
    ActionRef {
        feature: "governed-host-job-end".into(),
        action: value.into(),
    }
}

fn domain() -> ResourceDomain {
    ResourceDomain {
        authority: principal("resource-owner"),
        namespace: "shell-work".into(),
    }
}

fn ceiling(action_name: &str) -> ExecutionRestrictions {
    let mut bounds = ExecutionRestrictions::unrestricted();
    bounds.actions = ExactRestriction::exact([action(action_name)]);
    bounds.resource_domains = DomainRestriction::exact([domain()]);
    bounds.processors = ExactRestriction::exact([ProcessorRef::Principal {
        principal: principal("executor"),
    }]);
    bounds.audiences = ExactRestriction::exact([AudienceRef::Principal {
        principal: principal("requester"),
    }]);
    bounds
}

fn values(verb: &str) -> LocalOperationValues {
    LocalOperationValues {
        action: action(verb),
        resource_domain: domain(),
        processor: ProcessorRef::Principal {
            principal: principal("executor"),
        },
        audience: AudienceRef::Principal {
            principal: principal("requester"),
        },
    }
}

fn ingress_domain() -> ResourceDomain {
    ResourceDomain {
        authority: principal("ingress"),
        namespace: "prompts".into(),
    }
}

/// The original a prompt is bound to: the host's `work` in its source
/// owner's custody.
fn original(work: &str) -> OriginalWorkRef {
    OriginalWorkRef {
        authority: principal("source-owner"),
        work: id(work),
    }
}

fn occurrence(work: &str) -> EvidenceId {
    id(&format!("occurrence-{work}"))
}

/// What the host's owners were asked, as a row reads it.
#[derive(Default)]
struct Asked {
    /// Every tool call the operation owner was asked to authorize: the call
    /// id and the tool.
    tools: Vec<(String, String)>,
    /// Every retained resume the host was asked to authenticate: the run it
    /// names.
    retained_resumes: Vec<String>,
    /// How many times the invocation policy was asked to admit an original
    /// (the runtime authenticates one admission more than once).
    invocations: usize,
}

/// The trusted host's owners of the governed realm: the custody of
/// originals, the invocation policy, the operation owner and the
/// retained-resume check, over one shared state.
struct Host {
    /// The session's current scoped destination, set once the session exists.
    target: Mutex<Option<NativeWorkTarget>>,
    /// The operation grant every original's authority rests on.
    basis: Mutex<Option<WorkAuthorityBasis>>,
    /// The controller client the host supplies a retained resume.
    controller: Mutex<Option<ControllerModelClient>>,
    /// The host withdrew the starter's retained work: its current answer to
    /// a resume of it is a denial.
    retained_work_withdrawn: AtomicBool,
    asked: Mutex<Asked>,
}

impl Host {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            target: Mutex::new(None),
            basis: Mutex::new(None),
            controller: Mutex::new(None),
            retained_work_withdrawn: AtomicBool::new(false),
            asked: Mutex::new(Asked::default()),
        })
    }

    fn invocable(association: &InputAuthorityAssociation) -> bool {
        let claims = association.candidate();
        claims.requester == principal("requester")
            && claims.ingress_actor == principal("ingress")
            && claims.logical_executor == principal("executor")
            && claims.represented_subject.is_none()
    }

    fn tools_asked(&self) -> Vec<(String, String)> {
        self.asked.lock().expect("asked").tools.clone()
    }

    fn invocations_asked(&self) -> usize {
        self.asked.lock().expect("asked").invocations
    }

    fn retained_resumes_asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").retained_resumes.clone()
    }

    /// The host's retained-resume check: asked by the runtime for one staged
    /// run's work, it answers from the host's current rules and supplies the
    /// controller client itself.
    fn retained_resume_check(self: &Arc<Self>) -> Arc<NativeRetainedResumeCheck> {
        let host = Arc::clone(self);
        Arc::new(move |_runtime, _input, evidence| {
            host.asked
                .lock()
                .expect("asked")
                .retained_resumes
                .push(format!("{:?}", evidence.identity().run_id()));
            if host.retained_work_withdrawn.load(Ordering::SeqCst) {
                return Err(RetainedResumeError::Refused(denied()));
            }
            host.controller.lock().expect("controller").clone().ok_or(
                RetainedResumeError::Readiness(ControllerReadinessFailure::PolicyUnavailable),
            )
        })
    }
}

impl AuthenticatedOriginalSource for Host {
    fn authenticated_original(
        &self,
        ingress: &NativeIngressContext,
        _namespace: &QualifiedIngressNamespace,
        original: &OriginalWorkRef,
    ) -> Result<Option<AuthenticatedOriginal>, ControllerReadinessFailure> {
        if ingress.requester() != &principal("requester")
            || original.authority != principal("source-owner")
        {
            return Ok(None);
        }
        let target = self.target.lock().expect("target").clone();
        let basis = self.basis.lock().expect("basis").clone();
        Ok(target
            .zip(basis)
            .map(|(target, authority_basis)| AuthenticatedOriginal {
                original_work: original.clone(),
                occurrence_scope: occurrence(original.work.as_str()),
                original_authentication: evidence("original-authentication"),
                root_event: evidence("original-event"),
                contributing_work: Vec::new(),
                target,
                authority_basis,
            }))
    }

    fn retained_custody(
        &self,
        _namespace: &QualifiedIngressNamespace,
        _original: &OriginalWorkRef,
    ) -> Result<RetainedCustody, ControllerReadinessFailure> {
        Ok(RetainedCustody::NotRetained)
    }

    fn original_disposition(
        &self,
        _namespace: &QualifiedIngressNamespace,
        _original: &OriginalWorkRef,
    ) -> Result<OriginalDisposition, ControllerReadinessFailure> {
        Ok(OriginalDisposition::Active)
    }
}

impl ScopedMandateOwner for Host {
    fn authorize_invocation(
        &self,
        ingress: &NativeIngressContext,
        association: &InputAuthorityAssociation,
    ) -> Result<(), NativeAdmissionError> {
        self.asked.lock().expect("asked").invocations += 1;
        if ingress.requester() != &principal("requester") || !Self::invocable(association) {
            return Err(NativeAdmissionError::Refused(denied()));
        }
        Ok(())
    }
}

impl AdmittedWorkPolicyOwner for Host {
    fn authorize_admitted_work(
        &self,
        association: &InputAuthorityAssociation,
        _: &PreparedAuthorizationBinding,
        _: LocalPolicyPurpose,
        now_ms: u64,
    ) -> Result<WorkOwnerAllowance, meerkat_core::OperationAuthorizationError> {
        if !Self::invocable(association) {
            return Err(denied().into());
        }
        Ok(WorkOwnerAllowance {
            restrictions: ExecutionRestrictions::unrestricted(),
            expires_at_ms: now_ms + 60_000,
        })
    }
}

impl OperationPolicyOwner for Host {
    fn authorize_controller_admission(
        &self,
        _: &InputAuthorityAssociation,
        facts: &meerkat_core::ControllerModelFacts,
        _: u64,
    ) -> Result<ControllerAdmissionAllowance, meerkat_core::OperationAuthorizationError> {
        if facts.selection() != &selection()
            || facts.endpoint() != ENDPOINT
            || facts.wire_model() != MODEL
        {
            return Err(denied().into());
        }
        Ok(ControllerAdmissionAllowance {
            operation_values: vec![values("infer")],
            restrictions: ExecutionRestrictions::unrestricted(),
        })
    }

    fn authorize_operation(
        &self,
        _: &InputAuthorityAssociation,
        binding: &PreparedAuthorizationBinding,
        purpose: LocalPolicyPurpose,
        now_ms: u64,
    ) -> Result<LocalPolicyAllowance, meerkat_core::OperationAuthorizationError> {
        let verb = match &binding.facts().operation {
            AuthorizationOperation::Model(facts)
                if purpose == LocalPolicyPurpose::Controller
                    && selection().matches_model_facts(facts)
                    && facts.endpoint.as_ref() == ENDPOINT
                    && facts.wire_model.as_ref() == MODEL =>
            {
                "infer"
            }
            // The host permits the agent its own shell and its own read of a
            // job: the dispatcher's builtin tools of those two names.
            AuthorizationOperation::Tool(facts) => {
                self.asked
                    .lock()
                    .expect("asked")
                    .tools
                    .push((facts.call_id.to_string(), facts.name.to_string()));
                if purpose != LocalPolicyPurpose::Operation
                    || !PERMITTED_TOOLS.contains(&facts.name.as_str())
                    || !matches!(facts.target, ToolAuthorizationTarget::Dispatcher(_))
                {
                    return Err(denied().into());
                }
                "execute"
            }
            _ => return Err(denied().into()),
        };
        Ok(LocalPolicyAllowance {
            operation_values: vec![values(verb)],
            restrictions: ExecutionRestrictions::unrestricted(),
            expires_at_ms: now_ms + 60_000,
            review_tier: meerkat_core::authorization::OperationReviewTier::R1,
        })
    }
}

/// One background-job block of a system notice, as a request held it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct JobBlock {
    job_id: String,
    status: JobEndStatus,
    detail: Option<String>,
    persisted: bool,
}

fn job_blocks(messages: &[Message]) -> Vec<JobBlock> {
    messages
        .iter()
        .filter_map(|message| match message {
            Message::SystemNotice(notice) => Some(notice),
            _ => None,
        })
        .flat_map(|notice| notice.blocks.iter())
        .filter_map(|block| match block {
            SystemNoticeBlock::BackgroundJob {
                job_id,
                status,
                detail,
                persisted,
                ..
            } => Some(JobBlock {
                job_id: job_id.clone(),
                status: *status,
                detail: detail.clone(),
                persisted: *persisted,
            }),
            _ => None,
        })
        .collect()
}

/// The part of a request that is new since the model last answered:
/// everything after its last assistant message.
fn new_part(messages: &[Message]) -> &[Message] {
    let from = messages
        .iter()
        .rposition(|message| matches!(message, Message::BlockAssistant(_)))
        .map_or(0, |at| at + 1);
    &messages[from..]
}

/// The tool result that answers `call_id` in `messages`.
fn answer_in(messages: &[Message], call_id: &str) -> Option<ToolResult> {
    messages.iter().find_map(|message| match message {
        Message::ToolResults { results, .. } => results
            .iter()
            .find(|result| result.tool_use_id == call_id)
            .cloned(),
        _ => None,
    })
}

/// The job id a tool answer names: `job_` and a hyphenated hex id.
fn job_id_in(text: &str) -> Option<String> {
    text.match_indices("job_").find_map(|(at, _)| {
        let id: String = text[at + 4..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
            .collect();
        (id.len() >= 32).then(|| format!("job_{id}"))
    })
}

type ScriptedCall = (String, &'static str, Value);

/// One act of the stand-in: the request whose new part held the durable
/// record, the record, and the id of the call it built from it.
#[derive(Debug, Clone)]
struct Acted {
    request: usize,
    block: JobBlock,
    call_id: String,
}

/// The stand-in controller. Every request passes its native controller
/// authorization before it is answered; a request that arrives without one
/// is counted. Calls the row queued come first, one per request; with none
/// queued it reads the status of the job a DURABLE record in the request's
/// new part names (the record only a job end's own turn carries), or
/// answers plain text. Every request is kept.
struct StandIn {
    queue: Mutex<VecDeque<ScriptedCall>>,
    requests: Mutex<Vec<Vec<Message>>>,
    acted: Mutex<Vec<Acted>>,
    /// With a durable record and nothing queued, start another background
    /// job instead of reading the ended job's status (the chain row).
    chains: AtomicBool,
    unauthorized: AtomicUsize,
}

impl StandIn {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::default(),
            requests: Mutex::default(),
            acted: Mutex::default(),
            chains: AtomicBool::new(false),
            unauthorized: AtomicUsize::new(0),
        })
    }

    fn push(&self, id: &str, name: &'static str, args: Value) {
        self.queue
            .lock()
            .expect("queue")
            .push_back((id.to_string(), name, args));
    }

    fn calls(&self) -> usize {
        self.requests.lock().expect("requests").len()
    }

    fn request(&self, index: usize) -> Option<Vec<Message>> {
        self.requests.lock().expect("requests").get(index).cloned()
    }

    fn acted(&self) -> Vec<Acted> {
        self.acted.lock().expect("acted").clone()
    }

    /// The answer to the call `call_id` as the model was sent it.
    fn answer(&self, call_id: &str) -> Option<ToolResult> {
        let requests = self.requests.lock().expect("requests");
        requests
            .iter()
            .rev()
            .find_map(|messages| answer_in(messages, call_id))
    }

    /// How many of the requests so far hold a durable record of `job_id`.
    fn requests_with_a_durable_record_of(&self, job_id: &str) -> usize {
        self.requests
            .lock()
            .expect("requests")
            .iter()
            .filter(|messages| {
                job_blocks(messages)
                    .iter()
                    .any(|block| block.persisted && block.job_id == job_id)
            })
            .count()
    }

    fn respond<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        let index = {
            let mut requests = self.requests.lock().expect("requests");
            requests.push(request.messages.clone());
            requests.len() - 1
        };
        let queued = self.queue.lock().expect("queue").pop_front();
        let next = queued.or_else(|| {
            let mut acted = self.acted.lock().expect("acted");
            let block = job_blocks(new_part(&request.messages))
                .into_iter()
                .filter(|block| block.persisted)
                .find(|block| acted.iter().all(|done| done.block.job_id != block.job_id))?;
            let call_id = format!("stand_in_act_{}", acted.len());
            let call = if self.chains.load(Ordering::SeqCst) {
                (
                    call_id.clone(),
                    "shell",
                    json!({ "command": CHAINED_JOB, "background": true }),
                )
            } else {
                (
                    call_id.clone(),
                    "shell_job_status",
                    json!({ "job_id": block.job_id }),
                )
            };
            acted.push(Acted {
                request: index,
                block,
                call_id,
            });
            Some(call)
        });
        let events: Vec<Result<LlmEvent, LlmError>> = match next {
            Some((id, name, args)) => vec![
                Ok(LlmEvent::ToolCallComplete {
                    id,
                    name: name.to_string(),
                    args,
                    meta: None,
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                }),
            ],
            None => vec![
                Ok(LlmEvent::TextDelta {
                    delta: format!("reply-{index}"),
                    meta: None,
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::EndTurn),
                }),
            ],
        };
        Box::pin(futures::stream::iter(events))
    }
}

#[async_trait::async_trait]
impl LlmClient for StandIn {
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
        Some(selection())
    }
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        // Work that reaches the provider outside the prepared entry carries
        // no controller authorization.
        self.unauthorized.fetch_add(1, Ordering::SeqCst);
        self.respond(request)
    }
    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        match request.authorization() {
            None => {
                self.unauthorized.fetch_add(1, Ordering::SeqCst);
            }
            Some(authorization) => {
                let check = authorization
                    .prepare(model_facts())
                    .expect("native controller authorization")
                    .current()
                    .expect("final controller entry check");
                check
                    .observe_entry(meerkat_core::OperationEntryBoundary::ModelRequest)
                    .expect("transport entry");
                check
                    .observe_outcome(OperationObservedOutcome::HttpResponse { status: 200 })
                    .expect("fixture response");
            }
        }
        self.respond(request.request())
    }
    fn provider(&self) -> Provider {
        Provider::Anthropic
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

/// One event of the session's own event channel.
struct SeenEvent {
    at: Duration,
    name: String,
}

/// The session's event channel, read from before its first turn.
#[derive(Clone)]
struct Events(Arc<Mutex<Vec<SeenEvent>>>);

impl Events {
    fn read(mut stream: meerkat_core::comms::EventStream, started: Instant) -> Self {
        let sink: Arc<Mutex<Vec<SeenEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let events = Self(Arc::clone(&sink));
        tokio::spawn(async move {
            while let Some(envelope) = stream.next().await {
                sink.lock().expect("events").push(SeenEvent {
                    at: started.elapsed(),
                    name: meerkat_core::agent_event_type(&envelope.payload).to_string(),
                });
            }
            sink.lock().expect("events").push(SeenEvent {
                at: started.elapsed(),
                name: CHANNEL_ENDED.to_string(),
            });
        });
        events
    }

    /// How many events named `name` arrived at or after `from_ms`.
    fn named(&self, name: &str, from_ms: u128) -> usize {
        self.0
            .lock()
            .expect("events")
            .iter()
            .filter(|event| event.name == name && event.at.as_millis() >= from_ms)
            .count()
    }

    fn line(&self, from_ms: u128) -> String {
        let events = self.0.lock().expect("events");
        let line: Vec<String> = events
            .iter()
            .filter(|event| event.at.as_millis() >= from_ms)
            .map(|event| format!("+{} {}", event.at.as_millis(), event.name))
            .collect();
        line.join(", ")
    }
}

/// The realm's grant owner as the operator provisions it beside the
/// materialized realm, released before the governed open: the controller
/// grant and the operation grant every original's authority rests on.
fn provision_grants(paths: &RealmPaths) -> (GrantLineageRef, GrantLineageRef) {
    let path = meerkat_store::grant_owner_store_path(&paths.root);
    std::fs::create_dir_all(path.parent().expect("authorization dir")).expect("dir");
    let owner = LocalGrantAuthority::new_durable(
        &meerkat_core::AdmissionGuard::none(),
        LocalGrantConfiguration {
            root: principal("grant-owner"),
            namespace: id("governed-host-job-end-grants"),
            generation: 1,
        },
        Arc::new(FileGrantOwnerStore::new(
            path,
            GrantLogFence::NotAdmissionRead,
        )),
        LocalAuthorizationPublication::new(),
        Arc::new(HostAuthorizationClock),
    )
    .expect("provisioned grant owner");
    let controller = owner
        .issue_root(
            &meerkat_core::AdmissionGuard::none(),
            &principal("grant-owner"),
            id("controller"),
            principal("executor"),
            None,
            ceiling("infer"),
        )
        .expect("the controller grant");
    let operation = owner
        .issue_root(
            &meerkat_core::AdmissionGuard::none(),
            &principal("grant-owner"),
            id("own-shell"),
            principal("executor"),
            None,
            ceiling("execute"),
        )
        .expect("the operation grant");
    (controller, operation)
}

/// The realm on disk and its grants, provisioned once. A row opens it once,
/// or again after it ended a composition (a restart), in this process or in
/// another: the grants are kept beside the realm for a later process.
struct Provisioned {
    root: std::path::PathBuf,
    /// The directory's owner, in the process that made it.
    _temp: Option<tempfile::TempDir>,
    controller_grant: GrantLineageRef,
    operation_grant: GrantLineageRef,
}

impl Provisioned {
    /// The name of the file that keeps the two grants beside the realm.
    const GRANTS: &'static str = "provisioned-grants.json";

    /// A realm in a directory of its own: materialized, its grant owner
    /// provisioned beside it and released.
    async fn new() -> Arc<Self> {
        let temp = tempfile::tempdir().expect("state root");
        let root = temp.path().to_path_buf();
        Self::provision(root, Some(temp)).await
    }

    /// The same, under `root`, which another process owns.
    async fn at(root: &Path) -> Arc<Self> {
        Self::provision(root.to_path_buf(), None).await
    }

    async fn provision(root: std::path::PathBuf, temp: Option<tempfile::TempDir>) -> Arc<Self> {
        drop(open_realm(&root, RealmGovernance::Ungoverned).await);
        let paths = meerkat_store::realm_paths_in(&root, REALM);
        let (controller_grant, operation_grant) = provision_grants(&paths);
        std::fs::write(
            root.join(Self::GRANTS),
            serde_json::to_vec(&(&controller_grant, &operation_grant)).expect("grants as json"),
        )
        .expect("keep the grants beside the realm");
        Arc::new(Self {
            root,
            _temp: temp,
            controller_grant,
            operation_grant,
        })
    }

    /// A realm an earlier process provisioned under `root`, with the grants
    /// it kept there. `temp` is the directory's owner, when this process
    /// made it.
    fn existing(root: &Path, temp: Option<tempfile::TempDir>) -> Arc<Self> {
        let (controller_grant, operation_grant) = serde_json::from_slice(
            &std::fs::read(root.join(Self::GRANTS)).expect("the grants kept beside the realm"),
        )
        .expect("the kept grants");
        Arc::new(Self {
            root: root.to_path_buf(),
            _temp: temp,
            controller_grant,
            operation_grant,
        })
    }
}

/// Which life of the realm a composition is.
enum Life {
    /// The first: a new session. `delivery` arms the host's delivery owner.
    First { delivery: bool },
    /// After a restart: the stored session `session_id` is built again, the
    /// host's delivery owner is armed, and the row's prompts are numbered
    /// after the `prompts` the earlier life bound.
    Restarted {
        session_id: SessionId,
        prompts: usize,
    },
}

/// One process's composition of the governed realm with the host's own
/// owners, and its one session.
struct Governed {
    row: &'static str,
    started: Instant,
    realm: Arc<Provisioned>,
    host: Arc<Host>,
    stand_in: Arc<StandIn>,
    machine: Arc<MeerkatMachine>,
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    session_id: SessionId,
    controller: ControllerModelClient,
    controller_grant: GrantLineageRef,
    operation_grant: GrantLineageRef,
    target: Mutex<NativeWorkTarget>,
    events: Events,
    /// How many prompts the row bound: each is an original of its own.
    prompts: AtomicUsize,
    /// The host's delivery owner and its passes, when this life arms one.
    _delivery: Option<RuntimeDeliveryOwnerHandle>,
    delivery_passes: Option<tokio::sync::watch::Receiver<RuntimeDeliveryPass>>,
    continuations: ContinuationOwnerService,
}

async fn open_realm(root: &Path, governance: RealmGovernance) -> meerkat::PersistenceBundle {
    open_governed_realm_persistence_with_provider(
        &DiskStorageProvider,
        root,
        REALM,
        Some(RealmBackend::Sqlite),
        None,
        None,
        governance,
    )
    .await
    .expect("the realm opens")
    .1
}

impl Governed {
    /// A newly provisioned realm, opened governed with the host's owners and
    /// its delivery owner armed.
    async fn open(row: &'static str) -> Self {
        Self::open_life(
            row,
            Provisioned::new().await,
            Life::First { delivery: true },
        )
        .await
    }

    /// One life of the provisioned realm: opened governed with the host's
    /// owners, composed, with its session built.
    async fn open_life(row: &'static str, realm: Arc<Provisioned>, life: Life) -> Self {
        let started = Instant::now();
        println!(
            "OBS {row} a life of the realm started at {} (UTC wall clock); every later time of this life is milliseconds from here",
            chrono::Utc::now().to_rfc3339()
        );
        let root = realm.root.as_path();
        let controller_grant = realm.controller_grant.clone();
        let operation_grant = realm.operation_grant.clone();
        let (arm_delivery, stored_session, prompts_before) = match life {
            Life::First { delivery } => (delivery, None, 0),
            Life::Restarted {
                session_id,
                prompts,
            } => (true, Some(session_id), prompts),
        };
        let host = Host::new();
        *host.basis.lock().expect("basis") = Some(WorkAuthorityBasis::GrantLineage {
            lineage: vec![operation_grant.clone()],
        });
        let bundle = open_realm(
            root,
            RealmGovernance::Governed(Box::new(GovernedRealmBootstrap {
                ingress_domain: ingress_domain(),
                originals: host.clone(),
                invocation: ScopedInvocation::from_policy(host.clone()),
                operation_owner: host.clone(),
                retained_resume: Some(host.retained_resume_check()),
                kept_original: None,
                publication: LocalAuthorizationPublication::new(),
                clock: Arc::new(HostAuthorizationClock),
            })),
        )
        .await;
        assert!(
            bundle
                .runtime_adapter()
                .has_native_work_authorization_host(),
            "the governed open installed no work authorization host"
        );

        let stand_in = StandIn::new();
        let mut config = Config::default();
        config.shell.program = "sh".to_string();
        config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
        let factory = AgentFactory::new(root.join("sessions")).shell(true);
        let mut builder = FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(Arc::clone(&stand_in) as Arc<dyn LlmClient>);
        // The realm's delivery inbox and job store, for the host's delivery
        // owner below.
        let delivery_inbox = bundle.runtime_delivery_inbox();
        let job_store = bundle.job_store();
        let (service, machine) = build_runtime_backed_service(builder, 4, bundle)
            .expect("compose the runtime-backed service");
        let service = Arc::new(service);
        // The host's delivery owner, armed over the realm's own inbox as a
        // stock host arms it: the low-level composition arms none, and a
        // committed continuation row is drained by this owner alone.
        let delivery_host = SessionServiceDeliveryHost::new(
            &service,
            &machine,
            DetachedJobService::new(job_store.clone()),
            Some(REALM.to_string()),
        );
        // The reader of a committed continuation's status, over the same
        // inbox the runtime's carrier commits a job's end to.
        let continuations = ContinuationOwnerService::new(
            delivery_inbox.clone(),
            Arc::new(SessionAddressResolver),
            Arc::clone(&machine),
        );
        let delivery = arm_delivery.then(|| {
            RuntimeDeliveryOwner::new(job_store, delivery_inbox)
                .with_attachment_commits(machine.subscribe_attachment_commits())
                .with_run_settlements(machine.subscribe_run_settlements())
                .arm(Arc::new(delivery_host))
                .expect("arm the host's delivery owner")
        });
        let delivery_passes = delivery
            .as_ref()
            .map(RuntimeDeliveryOwnerHandle::subscribe_passes);

        // The session, prepared as a governed host prepares it: bindings,
        // the session built on them, its executor, its pinned controller. A
        // restarted life builds the stored session again.
        let (seed, intent) = match &stored_session {
            None => (Session::new(), meerkat_core::SessionBuildIntent::Mint),
            Some(session_id) => (
                service
                    .load_authoritative_session(session_id)
                    .await
                    .expect("load the stored session")
                    .expect("the store holds the session"),
                meerkat_core::SessionBuildIntent::Resume,
            ),
        };
        let session_id = seed.id().clone();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings");
        service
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
                    resume_session_intent: intent,
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("the session is created");
        let witness = service
            .live_session_actor_witness(&session_id)
            .await
            .expect("live session actor");
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(
                    PersistentRuntimeExecutor::new(
                        Arc::clone(&service),
                        Arc::clone(&machine),
                        session_id.clone(),
                    )
                    .with_publication_actor_witness(witness.clone())
                    .expect("the executor holds the live actor's publication authority"),
                ),
            )
            .await
            .expect("executor registration");
        let controller = {
            let lease = service
                .acquire_live_session_actor_turn_boundary_lease_exact(&witness)
                .await
                .expect("turn boundary lease")
                .expect("live actor");
            service
                .pin_controller_client_for_actor(&lease)
                .await
                .expect("pinned controller")
        };
        assert_eq!(controller.selection(), &selection());
        meerkat_core::publish_token_lifecycle_acquired_for_identity_within(
            &machine.generated_auth_lease_handle(),
            controller.selection().credential(),
            &meerkat_core::auth::PersistedTokens::api_key("synthetic-governed-host-job-end"),
            tokio::time::Instant::now() + TURN_BOUND,
        )
        .await
        .expect("controller credential");
        *host.controller.lock().expect("controller") = Some(controller.clone());

        // The session's scoped destination: the host binds it, and every
        // original is addressed to it.
        let target = NativeWorkTarget {
            logical_owner: principal("native-owner"),
            logical_runtime: id(&LogicalRuntimeId::for_session(&session_id).to_string()),
            context: id("native-context"),
            context_generation: 1,
            audience: AudienceRef::Principal {
                principal: principal("requester"),
            },
        };
        let registration = machine
            .current_session_registration_witness(&session_id)
            .await
            .expect("the session's current registration");
        machine
            .bind_scoped_context(&registration, &target)
            .await
            .expect("bind the session's scoped destination");
        *host.target.lock().expect("target") = Some(target.clone());

        let stream = service
            .subscribe_session_events(&session_id)
            .await
            .expect("open the session's event channel");
        let events = Events::read(stream, started);
        println!(
            "OBS {row} governed session {session_id} built at +{} ms ({}); its event channel is read; the host's delivery owner is armed: {arm_delivery}",
            started.elapsed().as_millis(),
            if stored_session.is_some() {
                "the stored session, built again"
            } else {
                "a new session"
            }
        );
        Self {
            row,
            started,
            realm,
            host,
            stand_in,
            machine,
            service,
            session_id,
            controller,
            controller_grant,
            operation_grant,
            target: Mutex::new(target),
            events,
            prompts: AtomicUsize::new(prompts_before),
            _delivery: delivery,
            delivery_passes,
            continuations,
        }
    }

    fn now(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    /// The realm's directory on disk: where a row keeps its marker files.
    fn dir(&self) -> &Path {
        self.realm.root.as_path()
    }

    /// The last pass of the host's delivery owner, as text.
    fn last_delivery_pass(&self) -> String {
        self.delivery_passes.as_ref().map_or_else(
            || "NO DELIVERY OWNER ARMED".to_string(),
            |passes| format!("{:?}", passes.borrow().clone()),
        )
    }

    /// Ends this life as a process exit does: the session's registration
    /// torn down, its live actor discarded, the composition dropped, and the
    /// realm's machine (with the grant owner it holds) released. The session
    /// and how many prompts this life bound, for the next life.
    async fn end_life(self) -> (SessionId, usize) {
        let row = self.row;
        self.close().await;
        let machine = Arc::downgrade(&self.machine);
        let session_id = self.session_id.clone();
        let prompts = self.prompts.load(Ordering::SeqCst);
        drop(self);
        let released = tokio::time::timeout(TURN_BOUND, async {
            while machine.upgrade().is_some() {
                tokio::time::sleep(SAMPLE).await;
            }
        })
        .await
        .is_ok();
        println!("OBS {row} the life ended; the realm's machine was released: {released}");
        assert!(released, "the ended life's machine was not released");
        (session_id, prompts)
    }

    /// The session's destination moves to its next generation: the host
    /// binds it, and every later original is addressed to it.
    async fn supersede_destination(&self) {
        let next = {
            let mut target = self.target.lock().expect("target");
            target.context_generation += 1;
            target.clone()
        };
        let registration = self
            .machine
            .current_session_registration_witness(&self.session_id)
            .await
            .expect("the session's current registration");
        let bound = self.machine.bind_scoped_context(&registration, &next).await;
        *self.host.target.lock().expect("target") = Some(next.clone());
        println!(
            "OBS {} the session's destination moved to generation {} at +{} ms: {bound:?}",
            self.row,
            next.context_generation,
            self.now()
        );
        bound.expect("bind the session's next destination");
    }

    /// One governed prompt: an original of its own in the host's custody,
    /// bound to its final input with `bind_scoped_original`, admitted
    /// through the ordinary accept; the outcome as text.
    async fn prompt(&self, text: &str) -> String {
        let invocations_before = self.host.invocations_asked();
        let row = self.row;
        let asked = self.now();
        let work = format!("work-{}", self.prompts.fetch_add(1, Ordering::SeqCst) + 1);
        let candidate = InputAuthorityAssociationCandidate {
            requester: principal("requester"),
            ingress_actor: principal("ingress"),
            represented_subject: None,
            original_authentication: evidence("original-authentication"),
            logical_executor: principal("executor"),
            target: self.target.lock().expect("target").clone(),
            original_work: original(&work),
            root_event: evidence("original-event"),
            contributing_work: Vec::new(),
            authority_basis: WorkAuthorityBasis::GrantLineage {
                lineage: vec![self.operation_grant.clone()],
            },
            controller_grant_lineage: vec![self.controller_grant.clone()],
            controller_model: Some(self.controller.selection().clone()),
            controller_ceiling: ceiling("infer"),
            admitted_ceiling: ExecutionRestrictions::unrestricted(),
            source_observations: Vec::new(),
            ingress_namespace: QualifiedIngressNamespace {
                realm: RealmId::parse(REALM).expect("realm"),
                ingress: ingress_domain(),
                occurrence_scope: occurrence(&work),
            },
            contract: ContractRequirements::local_governed_v1(),
        };
        let bound = InputAuthorityAssociation::new(candidate)
            .map_err(|error| format!("REFUSED claims: {error:?}"))
            .and_then(|association| {
                bind_scoped_original(
                    Input::Prompt(PromptInput::new(text, None)),
                    association,
                    IdempotencyKey::new(format!("event-{work}")),
                    principal("requester"),
                    principal("ingress"),
                    RealmId::parse(REALM).expect("realm"),
                    // The first authentication of an original is the
                    // original's own authentication.
                    evidence("original-authentication"),
                    self.controller.clone(),
                )
                .map_err(|error| format!("REFUSED at binding: {error:?}"))
            });
        let outcome = match bound {
            Err(refusal) => refusal,
            Ok(input) => match self
                .machine
                .accept_input_with_completion(&self.session_id, input)
                .await
            {
                Err(error) => format!("REFUSED at admission: {error:?}"),
                Ok((_outcome, None)) => "accepted without a completion handle".to_string(),
                Ok((_outcome, Some(handle))) => {
                    match tokio::time::timeout(TURN_BOUND, handle.wait()).await {
                        Ok(Ok(CompletionOutcome::Completed(_))) => "completed".to_string(),
                        Ok(Ok(other)) => format!("other outcome: {other:?}"),
                        Ok(Err(error)) => format!("waiter error: {error:?}"),
                        Err(_) => "timed out".to_string(),
                    }
                }
            },
        };
        println!(
            "OBS {row} governed prompt {text:?} ({work}): asked at +{asked} ms, returned at +{} ms: {outcome}; model requests so far {}; the host's invocation policy was asked {} times for this one admission",
            self.now(),
            self.stand_in.calls(),
            self.host.invocations_asked() - invocations_before
        );
        outcome
    }

    /// The agent starts one background job by its own `shell` call in a
    /// governed turn; the job's id from the call's answer as the model was
    /// sent it.
    async fn start_job(&self, call_id: &str, command: &str) -> String {
        let row = self.row;
        self.stand_in.push(
            call_id,
            "shell",
            json!({ "command": command, "background": true }),
        );
        let outcome = self.prompt("start the job, then wait for it").await;
        assert_eq!(
            outcome, "completed",
            "the governed start turn did not complete"
        );
        let answer = self
            .stand_in
            .answer(call_id)
            .expect("the start call was not answered");
        println!(
            "OBS {row} the agent's own shell call {call_id}: is_error={} {}; tool calls the host's operation owner was asked: {:?}",
            answer.is_error,
            clip(&answer.text_content()),
            self.host.tools_asked()
        );
        assert!(
            !answer.is_error,
            "the host permits the shell, and the agent's own start was refused: the rig has no authorized starter"
        );
        job_id_in(&answer.text_content()).expect("the start call's answer names no job id")
    }

    /// The status of the continuation the runtime's carrier commits for the
    /// end of `job_id` (owed to this session under `shell:{job_id}`), by its
    /// kind: `NotCommitted`, `Pending`, `Applied`, `Stranded` or `Refused`
    /// with its reason.
    async fn job_end_continuation(&self, job_id: &str) -> String {
        use meerkat::ContinuationStatus as Status;
        let status = self
            .continuations
            .continuation_status(
                &ContinuationOwner::Session {
                    session_id: self.session_id.clone(),
                },
                &ContinuationKey::new(format!("shell:{job_id}")).expect("continuation key"),
            )
            .await;
        match status {
            Ok(Status::NotCommitted) => "NotCommitted".to_string(),
            Ok(Status::Pending { admitted, .. }) => {
                format!("Pending (admitted: {})", admitted.is_some())
            }
            Ok(Status::Applied { .. }) => "Applied".to_string(),
            Ok(Status::Stranded { cause, .. }) => format!("Stranded ({cause:?})"),
            Ok(Status::Refused { reason, .. }) => format!("Refused ({reason:?})"),
            Err(error) => format!("UNREADABLE: {error}"),
        }
    }

    /// Whether the session runs a turn now, by the service's own read.
    async fn is_active(&self) -> Option<bool> {
        self.service
            .read(&self.session_id)
            .await
            .ok()
            .map(|view| view.state.is_active)
    }

    /// Waits until the stand-in was sent more than `requests` requests,
    /// within `bound`.
    async fn request_after(&self, requests: usize, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        while self.stand_in.calls() <= requests && Instant::now() < deadline {
            tokio::time::sleep(SAMPLE).await;
        }
        self.stand_in.calls() > requests
    }

    /// The durable job records in the new part of request `index`.
    fn records_in_new_part(&self, index: usize) -> Vec<JobBlock> {
        job_blocks(new_part(&self.stand_in.request(index).unwrap_or_default()))
            .into_iter()
            .filter(|block| block.persisted)
            .collect()
    }

    /// End this process's composition as a process exit would begin it.
    async fn close(&self) {
        let unregistered = self
            .machine
            .unregister_current_session_registration_until_terminal(&self.session_id)
            .await;
        let discarded = self.service.discard_live_session(&self.session_id).await;
        println!(
            "OBS {} the session's registration torn down: {unregistered:?}; its live actor discarded: {discarded:?}",
            self.row
        );
    }
}

/// A job that waits for `release` to exist, then prints `token`.
fn held_job(release: &Path, token: &str) -> String {
    format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}",
        release.display()
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_authorized_governed_starters_job_end_starts_one_governed_turn_under_a_retained_resume()
{
    let realm = Governed::open("A1").await;
    let row = realm.row;
    let release = realm.dir().join("RELEASE");
    let job_id = realm
        .start_job("a1_start", &held_job(&release, "a1-result-token"))
        .await;

    // Idle, with the job still held: nothing asks the model.
    let requests_idle = realm.stand_in.calls();
    let active_before = realm.is_active().await;
    let tools_before = realm.host.tools_asked().len();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let requests_while_held = realm.stand_in.calls() - requests_idle;
    println!(
        "OBS {row} job {job_id} started by the agent's own governed shell call; before the release: is_active {active_before:?}; model requests in 1 s with the job held: {requests_while_held}; retained resumes the host was asked so far: {:?}",
        realm.host.retained_resumes_asked()
    );

    // The job's own end is the only thing that happens from here on.
    let released_at = realm.now();
    std::fs::write(&release, b"go").expect("release the job");
    let woke = realm.request_after(requests_idle, JOB_END_BOUND).await;
    tokio::time::sleep(QUIET_WINDOW).await;
    let new_requests = realm.stand_in.calls() - requests_idle;
    let runs_started = realm.events.named("run_started", released_at);
    let runs_completed = realm.events.named("run_completed", released_at);
    let records = realm.records_in_new_part(requests_idle);
    let acted = realm.stand_in.acted();
    let resumes = realm.host.retained_resumes_asked();
    let tools_in_the_turn: Vec<(String, String)> = realm
        .host
        .tools_asked()
        .into_iter()
        .skip(tools_before)
        .collect();
    let status_answer = acted
        .first()
        .and_then(|act| realm.stand_in.answer(&act.call_id));
    println!(
        "OBS {row} after the release (+{released_at} ms): woke={woke}; new model requests {new_requests}; runs started {runs_started}, completed {runs_completed}; retained resumes the host was asked: {resumes:?}; durable records in the new run's first request: {records:?}"
    );
    println!(
        "OBS {row} the host's delivery owner's last pass: {}; the job end's continuation: {}",
        realm.last_delivery_pass(),
        realm.job_end_continuation(&job_id).await
    );
    println!(
        "OBS {row} the stand-in's acts: {acted:?}; tool calls the host's operation owner was asked in the new turn: {tools_in_the_turn:?}; the status call's answer: {}; requests without controller authorization {}; events: {}",
        status_answer
            .as_ref()
            .map_or("NO ANSWER".to_string(), |answer| format!(
                "is_error={} {}",
                answer.is_error,
                clip(&answer.text_content())
            )),
        realm.stand_in.unauthorized.load(Ordering::SeqCst),
        realm.events.line(released_at)
    );

    assert_eq!(active_before, Some(false), "the agent was not idle");
    assert_eq!(requests_while_held, 0, "the idle agent asked the model");
    assert!(
        woke,
        "an authorized governed starter's job end started no model request"
    );
    assert_eq!(runs_started, 1, "the end did not start exactly one run");
    assert_eq!(runs_completed, 1, "the new run did not complete");
    assert!(
        !resumes.is_empty(),
        "the turn started without the host authenticating a retained resume"
    );
    assert_eq!(
        records.len(),
        1,
        "the new run's first request does not hold exactly one durable job record"
    );
    assert_eq!(records[0].job_id, job_id);
    assert_eq!(records[0].status, JobEndStatus::Completed);
    assert!(
        records[0]
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("a1-result-token")),
        "the record does not carry the job's result"
    );
    assert_eq!(acted.len(), 1, "the stand-in did not act exactly once");
    assert_eq!(
        acted[0].request, requests_idle,
        "the stand-in did not act on the new run's first request"
    );
    assert_eq!(acted[0].block.job_id, job_id);
    assert_eq!(
        tools_in_the_turn,
        [(acted[0].call_id.clone(), "shell_job_status".to_string())],
        "the woken turn's tool call did not go through the host's operation owner once"
    );
    assert!(
        status_answer.is_some_and(
            |answer| !answer.is_error && answer.text_content().contains("a1-result-token")
        ),
        "the woken turn's permitted call did not reach the job's result"
    );
    assert_eq!(
        realm.stand_in.unauthorized.load(Ordering::SeqCst),
        0,
        "a request reached the controller without its authorization"
    );
    realm.close().await;
}

/// What a row reads after an end that must start no turn: the model
/// requests and runs since the end, and what the host was asked.
struct NoTurn {
    asked_the_model: usize,
    runs_started: usize,
}

impl Governed {
    async fn watch_for_no_turn(&self, requests_idle: usize, ended_at: u128) -> NoTurn {
        // Twice the quiet window: longer than the wake's own retry ladder
        // (one second at most) and than the wake of the first row.
        tokio::time::sleep(QUIET_WINDOW * 2).await;
        NoTurn {
            asked_the_model: self.stand_in.calls() - requests_idle,
            runs_started: self.events.named("run_started", ended_at),
        }
    }

    /// The next governed prompt after an end that started no turn: the
    /// job's ordinary notice rides that turn once, not persisted, and no
    /// request ever holds a durable record of the job. With `shell_first`
    /// the agent makes one permitted `shell_job_status` call in that turn
    /// (a session built again learns of an ended job when its shell is
    /// first used), and the notice may ride any request of the turn; without
    /// it the notice rides the turn's first request.
    async fn notice_rides_the_next_prompt(&self, job_id: &str, token: &str, shell_first: bool) {
        let row = self.row;
        if shell_first {
            self.stand_in.push(
                "next_prompt_status",
                "shell_job_status",
                json!({ "job_id": job_id }),
            );
        }
        let first_request = self.stand_in.calls();
        let prompt_from = self.now();
        let outcome = self.prompt("what happened?").await;
        let requests_after_turn = self.stand_in.calls();
        // The requests of the turn whose new part tells the job's end: a
        // block that carries the job's result and names the job. After a
        // restart the session's shell learns of the ended job again and its
        // notice names the job's operation, not the id of the start receipt,
        // so there the row knows the block by the result alone.
        let told: Vec<(usize, Vec<JobBlock>)> = (first_request..requests_after_turn)
            .filter_map(|index| {
                let messages = self.stand_in.request(index)?;
                let blocks: Vec<JobBlock> = job_blocks(new_part(&messages))
                    .into_iter()
                    .filter(|block| {
                        block
                            .detail
                            .as_deref()
                            .is_some_and(|detail| detail.contains(token))
                            && (shell_first || block.job_id == job_id)
                    })
                    .collect();
                (!blocks.is_empty()).then_some((index, blocks))
            })
            .collect();
        tokio::time::sleep(QUIET_WINDOW).await;
        let unasked = self.stand_in.calls() - requests_after_turn;
        let every_block: Vec<(usize, Vec<JobBlock>)> = (first_request..requests_after_turn)
            .map(|index| {
                (
                    index,
                    job_blocks(&self.stand_in.request(index).unwrap_or_default()),
                )
            })
            .collect();
        println!(
            "OBS {row} the next governed prompt's turn: every job block of each of its requests: {every_block:?}; its shell_job_status call's answer: {}; events: {}",
            self.stand_in.answer("next_prompt_status").map_or(
                "NOT MADE".to_string(),
                |answer| format!(
                    "is_error={} {}",
                    answer.is_error,
                    clip(&answer.text_content())
                )
            ),
            self.events.line(prompt_from)
        );
        println!(
            "OBS {row} the next governed prompt {outcome}; requests of its turn ({first_request}..{requests_after_turn}) whose new part names the job: {told:?}; runs started since the prompt {}; model requests after the turn {unasked}; requests holding a durable record of the job {}; requests without controller authorization {}",
            self.events.named("run_started", prompt_from),
            self.stand_in.requests_with_a_durable_record_of(job_id),
            self.stand_in.unauthorized.load(Ordering::SeqCst)
        );
        assert_eq!(
            outcome, "completed",
            "the next governed prompt did not complete"
        );
        assert_eq!(
            told.len(),
            1,
            "the next governed turn does not hold the job's notice in exactly one request"
        );
        if !shell_first {
            assert_eq!(
                told[0].0, first_request,
                "the job's notice does not ride the turn's first request"
            );
        }
        assert_eq!(told[0].1.len(), 1, "the request names the job twice");
        assert!(
            !told[0].1[0].persisted
                && told[0].1[0]
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains(token)),
            "the job's end did not ride the turn as the ordinary notice with its result"
        );
        assert_eq!(
            self.stand_in.requests_with_a_durable_record_of(job_id),
            0,
            "a governed request held a durable record of the job"
        );
        assert_eq!(
            self.events.named("run_started", prompt_from),
            1,
            "a run other than the governed prompt's started"
        );
        assert_eq!(unasked, 0, "something asked the model after the turn");
        assert_eq!(
            self.stand_in.unauthorized.load(Ordering::SeqCst),
            0,
            "a request reached the controller without its authorization"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_starter_whose_work_the_host_withdrew_gets_no_turn_and_the_notice_rides_the_next_prompt()
{
    let realm = Governed::open("A2").await;
    let row = realm.row;
    let release = realm.dir().join("RELEASE");
    let job_id = realm
        .start_job("a2_start", &held_job(&release, "a2-result-token"))
        .await;
    let requests_idle = realm.stand_in.calls();

    // Between the start and the end the host withdraws the starter's work:
    // its current answer to a resume of that run is a denial.
    realm
        .host
        .retained_work_withdrawn
        .store(true, Ordering::SeqCst);
    let ended_at = realm.now();
    std::fs::write(&release, b"go").expect("release the job");
    let seen = realm.watch_for_no_turn(requests_idle, ended_at).await;
    let resumes = realm.host.retained_resumes_asked();
    let continuation = realm.job_end_continuation(&job_id).await;
    println!(
        "OBS {row} job {job_id}: the host withdrew the starter's work, then the job ended at +{ended_at} ms; in {} ms after it: model requests {}, runs started {}; retained resumes the host was asked: {resumes:?}; the job end's continuation: {continuation}; events: {}",
        (QUIET_WINDOW * 2).as_millis(),
        seen.asked_the_model,
        seen.runs_started,
        realm.events.line(ended_at)
    );
    assert_eq!(
        seen.asked_the_model, 0,
        "a job end asked the model for a starter whose work the host withdrew"
    );
    assert_eq!(
        seen.runs_started, 0,
        "a job end started a run for a starter whose work the host withdrew"
    );
    assert!(
        !resumes.is_empty(),
        "the host was not asked for the retained resume it denies: no turn started for another reason, and the row shows nothing"
    );
    assert!(
        continuation.starts_with("Refused"),
        "the denied resume's continuation was not settled as refused: {continuation}"
    );
    realm
        .notice_rides_the_next_prompt(&job_id, "a2-result-token", false)
        .await;
    realm.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_starter_whose_destination_was_superseded_gets_no_turn_and_the_notice_rides_the_next_prompt()
 {
    let realm = Governed::open("A3").await;
    let row = realm.row;
    let release = realm.dir().join("RELEASE");
    let job_id = realm
        .start_job("a3_start", &held_job(&release, "a3-result-token"))
        .await;
    let requests_idle = realm.stand_in.calls();

    // Between the start and the end the session's destination moves to a
    // later generation: the starter's run was addressed to the earlier one.
    realm.supersede_destination().await;
    let resumes_before = realm.host.retained_resumes_asked().len();
    let ended_at = realm.now();
    std::fs::write(&release, b"go").expect("release the job");
    let seen = realm.watch_for_no_turn(requests_idle, ended_at).await;
    let resumes_since: Vec<String> = realm
        .host
        .retained_resumes_asked()
        .into_iter()
        .skip(resumes_before)
        .collect();
    let continuation = realm.job_end_continuation(&job_id).await;
    println!(
        "OBS {row} job {job_id}: the destination was superseded, then the job ended at +{ended_at} ms; in {} ms after it: model requests {}, runs started {}; retained resumes the host was asked since: {resumes_since:?}; the job end's continuation: {continuation}; events: {}",
        (QUIET_WINDOW * 2).as_millis(),
        seen.asked_the_model,
        seen.runs_started,
        realm.events.line(ended_at)
    );
    assert_eq!(
        seen.asked_the_model, 0,
        "a job end asked the model for a starter whose destination was superseded"
    );
    assert_eq!(
        seen.runs_started, 0,
        "a job end started a run for a starter whose destination was superseded"
    );
    assert!(
        resumes_since.is_empty(),
        "the host was asked for a resume whose destination was superseded: the runtime refuses it before any owner"
    );
    assert!(
        continuation.starts_with("Refused"),
        "the superseded resume's continuation was not settled as refused: {continuation}"
    );
    realm
        .notice_rides_the_next_prompt(&job_id, "a3-result-token", false)
        .await;
    realm.close().await;
}

impl Governed {
    /// Reads the job end's continuation until `settled` says so, within
    /// `bound`; the last status read.
    async fn job_end_continuation_within(
        &self,
        job_id: &str,
        bound: Duration,
        settled: impl Fn(&str) -> bool,
    ) -> String {
        let deadline = Instant::now() + bound;
        loop {
            let status = self.job_end_continuation(job_id).await;
            if settled(&status) || Instant::now() >= deadline {
                return status;
            }
            tokio::time::sleep(SAMPLE).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_governed_chain_of_job_end_turns_stops_at_eight_and_a_prompt_reopens_it() {
    let realm = Governed::open("A4").await;
    let row = realm.row;
    // Every job-end turn starts another job with the agent's own governed
    // shell call: an agent that never stops by itself.
    realm.stand_in.chains.store(true, Ordering::SeqCst);
    let from = realm.now();
    let first_job = realm.start_job("a4_start", CHAINED_JOB).await;

    // The chain runs until an end starts no run: watch until the count of
    // runs has not moved for twice the quiet window.
    let mut runs = realm.events.named("run_started", from);
    let mut quiet_since = Instant::now();
    let deadline = Instant::now() + Duration::from_mins(3);
    while quiet_since.elapsed() < QUIET_WINDOW * 2 && Instant::now() < deadline {
        tokio::time::sleep(SAMPLE).await;
        let now = realm.events.named("run_started", from);
        if now != runs {
            runs = now;
            quiet_since = Instant::now();
        }
    }
    let acted = realm.stand_in.acted();
    // The jobs in order: the first, then the one each job-end turn started.
    let mut jobs = vec![first_job];
    for act in &acted {
        let answer = realm
            .stand_in
            .answer(&act.call_id)
            .expect("a chained start call was not answered");
        jobs.push(job_id_in(&answer.text_content()).expect("a chained start names no job id"));
    }
    let mut continuations = Vec::new();
    for job in &jobs {
        continuations.push(realm.job_end_continuation(job).await);
    }
    let resumed_runs: std::collections::BTreeSet<String> =
        realm.host.retained_resumes_asked().into_iter().collect();
    println!(
        "OBS {row} the chain stopped at +{} ms: runs started {runs} (the start turn and {} for job ends); jobs the stand-in started from a durable record {}; the job ends' continuations in order: {continuations:?}; distinct runs the host was asked to resume: {}; the delivery owner's last pass: {}; events: {}",
        realm.now(),
        runs.saturating_sub(1),
        acted.len(),
        resumed_runs.len(),
        realm.last_delivery_pass(),
        realm.events.line(from)
    );

    assert_eq!(
        runs, 9,
        "the start turn and exactly eight governed turns for job ends, then none"
    );
    assert_eq!(
        acted.len(),
        8,
        "each of the eight turns started one more job"
    );
    assert_eq!(jobs.len(), 9);
    assert!(
        continuations[..8].iter().all(|status| status == "Applied"),
        "the first eight ends were not each admitted as a retained resume"
    );
    assert_eq!(
        continuations[8], "NotCommitted",
        "the ninth end was handed over past the chain bound"
    );
    assert_eq!(
        resumed_runs.len(),
        8,
        "the host was not asked for exactly eight runs' retained work"
    );
    for (act, job) in acted.iter().zip(&jobs) {
        assert_eq!(
            &act.block.job_id, job,
            "a job-end turn carried another job's record than the one that ended"
        );
    }

    // The ninth end rides the next governed prompt as the ordinary notice;
    // that prompt lets a job end start a turn again.
    realm.stand_in.chains.store(false, Ordering::SeqCst);
    realm
        .notice_rides_the_next_prompt(&jobs[8], "chained", false)
        .await;
    let again_from = realm.now();
    let again = realm
        .start_job("a4_again", "sleep 0.4; printf after-the-prompt")
        .await;
    let requests_idle = realm.stand_in.calls();
    let woke_again = realm.request_after(requests_idle, JOB_END_BOUND).await;
    tokio::time::sleep(QUIET_WINDOW).await;
    let again_continuation = realm.job_end_continuation(&again).await;
    let runs_again = realm.events.named("run_started", again_from);
    println!(
        "OBS {row} after the governed prompts: job {again}; its end woke the agent: {woke_again}; runs started since its start turn began {runs_again}; its continuation: {again_continuation}; durable records in the new run's first request: {:?}",
        realm.records_in_new_part(requests_idle)
    );
    assert!(
        woke_again,
        "after an admitted governed prompt a job's end did not start a turn again"
    );
    assert_eq!(
        runs_again, 2,
        "the start turn and one governed turn for the job it started"
    );
    assert_eq!(again_continuation, "Applied");
    assert_eq!(
        realm.stand_in.unauthorized.load(Ordering::SeqCst),
        0,
        "a request reached the controller without its authorization"
    );
    realm.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_end_committed_before_a_restart_is_refused_for_good_and_rides_the_next_prompt() {
    let provisioned = Provisioned::new().await;
    // The first life arms no delivery owner: the end's continuation is
    // committed and nothing drains it, as when the host stops in between.
    let first = Governed::open_life(
        "A5",
        Arc::clone(&provisioned),
        Life::First { delivery: false },
    )
    .await;
    let row = first.row;
    let release = first.dir().join("RELEASE");
    let job_id = first
        .start_job("a5_start", &held_job(&release, "a5-result-token"))
        .await;
    let requests_idle = first.stand_in.calls();
    let ended_at = first.now();
    std::fs::write(&release, b"go").expect("release the job");
    let committed = first
        .job_end_continuation_within(&job_id, JOB_END_BOUND, |status| {
            status.starts_with("Pending")
        })
        .await;
    let seen = first.watch_for_no_turn(requests_idle, ended_at).await;
    let asked_in_the_first_life = first.host.retained_resumes_asked();
    println!(
        "OBS {row} first life, no delivery owner: job {job_id} ended at +{ended_at} ms; its continuation: {committed}; in {} ms after it: model requests {}, runs started {}; retained resumes the host was asked: {asked_in_the_first_life:?}",
        (QUIET_WINDOW * 2).as_millis(),
        seen.asked_the_model,
        seen.runs_started
    );
    assert!(
        committed.starts_with("Pending"),
        "the end's continuation was not committed before the restart: {committed}"
    );
    assert_eq!(
        (seen.asked_the_model, seen.runs_started),
        (0, 0),
        "a turn started with no delivery owner armed"
    );
    let (session_id, prompts) = first.end_life().await;
    refused_for_good_in_the_next_life(
        "A5",
        provisioned,
        session_id,
        prompts,
        &job_id,
        "a5-result-token",
    )
    .await;
}

/// The life after a restart: the realm opened again, the stored session
/// built again, the host's delivery owner armed. The recovered registration
/// holds no starter fact, so a job end's continuation committed before the
/// restart is refused for good at the owner's pass: no turn, the host not
/// asked; the job's end reaches the agent as the ordinary notice once its
/// shell is used.
async fn refused_for_good_in_the_next_life(
    row: &'static str,
    provisioned: Arc<Provisioned>,
    session_id: SessionId,
    prompts: usize,
    job_id: &str,
    token: &str,
) {
    let second = Governed::open_life(
        row,
        provisioned,
        Life::Restarted {
            session_id,
            prompts,
        },
    )
    .await;
    let settled = second
        .job_end_continuation_within(job_id, JOB_END_BOUND, |status| {
            status.starts_with("Refused")
        })
        .await;
    let seen = second.watch_for_no_turn(0, 0).await;
    let asked_in_the_second_life = second.host.retained_resumes_asked();
    println!(
        "OBS {row} second life, delivery owner armed: the job end's continuation: {settled}; in {} ms: model requests {}, runs started {}; retained resumes the host was asked: {asked_in_the_second_life:?}; the delivery owner's last pass: {}; events: {}",
        (QUIET_WINDOW * 2).as_millis(),
        seen.asked_the_model,
        seen.runs_started,
        second.last_delivery_pass(),
        second.events.line(0)
    );
    assert!(
        settled.starts_with("Refused"),
        "the row committed before the restart was not refused for good: {settled}"
    );
    assert_eq!(
        (seen.asked_the_model, seen.runs_started),
        (0, 0),
        "a job end committed before a restart started a turn after it"
    );
    assert!(
        asked_in_the_second_life.is_empty(),
        "the host was asked to resume work for a registration that did not start the job"
    );
    second
        .notice_rides_the_next_prompt(job_id, token, true)
        .await;
    second.close().await;
}

// ---------------------------------------------------------------------------
// The restart as two OS processes
// ---------------------------------------------------------------------------
//
// A child host process (this test binary, started on one fixture test)
// provisions the realm, opens it governed with NO delivery owner, lets the
// agent start a background job that ends, and so leaves the job end's
// continuation committed and undelivered. It then ends: by an ordinary stop
// (the life ended in order, the process exits) in one row, killed in the
// other. This process then opens the same state as the next host.

/// Arms the child fixture and says how the child ends: `stop` or `kill`.
const CHILD_PHASE_ENV: &str = "MEERKAT_GOVERNED_JOB_END_CHILD_PHASE";
/// The state root the child provisions and the next process opens.
const CHILD_ROOT_ENV: &str = "MEERKAT_GOVERNED_JOB_END_CHILD_ROOT";
/// The child fixture's test name, as libtest's `--exact` matches it.
const CHILD_TEST: &str = "governed_host_first_life_child";
/// What the child's job prints.
const CHILD_TOKEN: &str = "two-process-result-token";
/// Bound on the child reaching its marker; a child that exits first fails
/// the row at once.
const CHILD_BOUND: Duration = Duration::from_mins(3);
/// The file the child writes last, when the row is committed (and, for an
/// ordinary stop, when its life has ended).
const CHILD_MARKER: &str = "child-done";

/// What the child host left for the next process, read from its files.
struct LeftByTheChild {
    session_id: SessionId,
    job_id: String,
    prompts: usize,
    /// The job end's continuation as the child last read it.
    continuation: String,
}

/// The first host process. Without its environment it does nothing, so a
/// plain run of this target stays harmless.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn governed_host_first_life_child() {
    let (Some(root), Some(phase)) = (
        std::env::var_os(CHILD_ROOT_ENV).map(std::path::PathBuf::from),
        std::env::var_os(CHILD_PHASE_ENV),
    ) else {
        return;
    };
    let first = Governed::open_life(
        "child",
        Provisioned::at(&root).await,
        Life::First { delivery: false },
    )
    .await;
    let job_id = first
        .start_job("child_start", &format!("sleep 0.3; printf {CHILD_TOKEN}"))
        .await;
    let continuation = first
        .job_end_continuation_within(&job_id, JOB_END_BOUND, |status| {
            status.starts_with("Pending")
        })
        .await;
    std::fs::write(root.join("child-session-id"), first.session_id.to_string())
        .expect("session id");
    std::fs::write(root.join("child-job-id"), &job_id).expect("job id");
    std::fs::write(root.join("child-continuation"), &continuation).expect("continuation");
    std::fs::write(
        root.join("child-prompts"),
        first.prompts.load(Ordering::SeqCst).to_string(),
    )
    .expect("prompts");
    if phase == "stop" {
        // An ordinary stop: the life ends in order, then the process exits.
        first.end_life().await;
        std::fs::write(root.join(CHILD_MARKER), b"stopped").expect("marker");
    } else {
        // The parent kills this process while the composition is live.
        std::fs::write(root.join(CHILD_MARKER), b"ready").expect("marker");
        std::future::pending::<()>().await;
    }
}

/// Starts the child host on `root`, waits for its marker, and ends it:
/// waits for its own exit after an ordinary stop, or kills it.
async fn run_the_first_host_process(row: &str, root: &Path, phase: &str) -> LeftByTheChild {
    let log = std::fs::File::create(root.join("child.log")).expect("child log");
    let mut child = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
        .env(CHILD_PHASE_ENV, phase)
        .env(CHILD_ROOT_ENV, root)
        .stdout(log.try_clone().expect("child log"))
        .stderr(log)
        .spawn()
        .expect("start the first host process");
    let child_log = || std::fs::read_to_string(root.join("child.log")).unwrap_or_default();
    let started = Instant::now();
    while !root.join(CHILD_MARKER).exists() {
        if let Some(status) = child.try_wait().expect("poll the first host process") {
            panic!(
                "the first host process exited before its marker ({status}): {}",
                child_log()
            );
        }
        if started.elapsed() > CHILD_BOUND {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "the first host process never reached its marker: {}",
                child_log()
            );
        }
        tokio::time::sleep(SAMPLE).await;
    }
    let ended = if phase == "stop" {
        // The child returns from its fixture test and exits by itself.
        let deadline = Instant::now() + CHILD_BOUND;
        loop {
            if let Some(status) = child.try_wait().expect("poll the first host process") {
                break format!("exited by itself: {status}");
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the stopped first host process did not exit: {}",
                    child_log()
                );
            }
            tokio::time::sleep(SAMPLE).await;
        }
    } else {
        child.kill().expect("kill the first host process");
        format!(
            "killed: {}",
            child.wait().expect("reap the first host process")
        )
    };
    let read = |name: &str| {
        std::fs::read_to_string(root.join(name))
            .unwrap_or_else(|error| panic!("the child left no {name}: {error}: {}", child_log()))
    };
    let left = LeftByTheChild {
        session_id: SessionId::parse(read("child-session-id").trim()).expect("session id"),
        job_id: read("child-job-id").trim().to_string(),
        prompts: read("child-prompts").trim().parse().expect("prompts"),
        continuation: read("child-continuation").trim().to_string(),
    };
    println!(
        "OBS {row} the first host process ({phase}) {ended} after {} ms; it left session {}, job {}, {} prompt(s) bound, the job end's continuation: {}",
        started.elapsed().as_millis(),
        left.session_id,
        left.job_id,
        left.prompts,
        left.continuation
    );
    left
}

/// One host process leaves a committed, undelivered job-end row and ends
/// (`phase`); this process is the next host on the same state.
async fn restart_as_two_processes(row: &'static str, phase: &str) {
    let temp = tempfile::tempdir().expect("state root");
    let root = temp.path().to_path_buf();
    let left = run_the_first_host_process(row, &root, phase).await;
    assert!(
        left.continuation.starts_with("Pending"),
        "the first host process left no committed, undelivered row: {}",
        left.continuation
    );
    refused_for_good_in_the_next_life(
        row,
        Provisioned::existing(&root, Some(temp)),
        left.session_id,
        left.prompts,
        &left.job_id,
        CHILD_TOKEN,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_end_left_by_a_host_process_that_stopped_is_refused_for_good_by_the_next_process() {
    restart_as_two_processes("T1", "stop").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_job_end_left_by_a_host_process_that_was_killed_is_refused_for_good_by_the_next_process()
{
    restart_as_two_processes("T2", "kill").await;
}
