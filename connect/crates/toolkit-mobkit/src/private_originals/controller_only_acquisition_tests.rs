//! Actual registered acquisition call during the same native controller-only A
//! turn. The physical model response is scripted; authority and tool feedback
//! are native. This does not claim a successful setup/helper or ready bootstrap.
use super::*;
use crate::installed_host::acquisition::{InstalledAcquisition, InstalledAcquisitionTools};
use futures::StreamExt;
use meerkat_core::{AgentToolDispatcher, ToolCallView, ToolDispatchContext, ToolResult};
use std::sync::{Mutex, atomic::AtomicBool};
use toolkit_store::ToolkitStore;

#[path = "acquisition_custody_progress_tests.rs"]
mod custody_progress;

#[async_trait]
trait FindDispatchProbe: Send + Sync {
    async fn inspect(&self, call: ToolCallView<'_>, context: &ToolDispatchContext);
}

const CALL: &str = "controller-only-find-and-install";

/// A control around the provider's handling of the first request: it runs
/// the handling it is given, once.
type AroundFirstRequest = Box<dyn FnOnce(&mut dyn FnMut()) + Send>;

pub(super) struct Script {
    tools: InstalledAcquisitionTools,
    dispatch: Arc<ObservedLeaf>,
    owner: Mutex<Option<Arc<InstalledAcquisition>>>,
    setup_timeout_ms: Option<u64>,
    admission_timeout_ms: Option<u64>,
    results: Mutex<Vec<ToolResult>>,
    hold_first_response: bool,
    first_response_entered: tokio::sync::Notify,
    first_response_release: tokio::sync::Semaphore,
    // Whether the first response's hold was entered. A request prepared
    // again for the first model operation is the same model call and is
    // not held a second time.
    first_response_held: AtomicBool,
    // The requests prepared so far for the first model operation.
    first_requests: AtomicUsize,
    // A control's action around the provider's handling of the first
    // request, taken by that request.
    around_first_request: Mutex<Option<AroundFirstRequest>>,
    // Fresh Finds the original's model makes after its first, one per later
    // model call of the same turn, in order, each once released.
    fresh_finds: Mutex<std::collections::VecDeque<String>>,
    fresh_release: tokio::sync::Semaphore,
    // The fresh Find each model operation was served, and whether its
    // release was taken. Core may prepare a request again for the same model
    // operation after its first attempt was refused before any response;
    // that attempt is the same model call.
    fresh_served: Mutex<std::collections::HashMap<String, (String, Arc<AtomicBool>)>>,
}
impl Script {
    pub(super) fn for_approved() -> Arc<Self> {
        Self::new()
    }
    pub(super) fn for_entered_workflow(observer: Arc<dyn DispatchObserver>) -> Arc<Self> {
        let mut script = Self::new_with_timeout(false, Duration::from_secs(60));
        Arc::get_mut(&mut script).unwrap().admission_timeout_ms = Some(60_000);
        *script.dispatch.observer.lock().unwrap() = Some(observer);
        script
    }
    pub(super) fn for_expiring_setup(timeout_ms: u64) -> Arc<Self> {
        let mut script = Self::new();
        Arc::get_mut(&mut script).unwrap().setup_timeout_ms = Some(timeout_ms);
        script
    }
    pub(super) fn setup_limits(&self) -> crate::installed_host::acquisition::InstalledSetupLimits {
        let mut limits = crate::installed_host::acquisition::InstalledSetupLimits::default();
        if let Some(timeout) = self.setup_timeout_ms {
            limits.setup_timeout_ms = timeout;
        }
        if let Some(timeout) = self.admission_timeout_ms {
            limits.admission_timeout_ms = timeout;
        }
        limits
    }
    pub(super) fn installed_owner(&self) -> Arc<InstalledAcquisition> {
        self.owner.lock().unwrap().as_ref().unwrap().clone()
    }
    pub(super) fn paused_for_helper_entry() -> Arc<Self> {
        Self::new_with_hold(true)
    }
    pub(super) fn paused_for_expiring_helper_entry(timeout_ms: u64) -> Arc<Self> {
        let mut script = Self::new_with_hold(true);
        Arc::get_mut(&mut script).unwrap().setup_timeout_ms = Some(timeout_ms);
        script
    }
    pub(super) async fn first_response_waiting(&self) {
        assert!(self.hold_first_response);
        self.first_response_entered.notified().await;
    }
    pub(super) fn release_first_response(&self) {
        assert!(self.hold_first_response);
        self.first_response_release.add_permits(1);
    }
    pub(super) fn observations(&self) -> (Vec<ToolResult>, usize, usize) {
        (
            self.results.lock().unwrap().clone(),
            self.dispatch.resolved.load(Ordering::SeqCst),
            self.dispatch.entered.load(Ordering::SeqCst),
        )
    }
    fn new() -> Arc<Self> {
        Self::new_with_hold(false)
    }
    fn new_with_hold(hold_first_response: bool) -> Arc<Self> {
        Self::new_with_timeout(hold_first_response, Duration::from_secs(10))
    }
    fn new_with_timeout(hold_first_response: bool, timeout: Duration) -> Arc<Self> {
        let tools = InstalledAcquisitionTools::new(timeout).unwrap();
        let dispatch = Arc::new(ObservedLeaf {
            inner: tools.acquisition_tool(),
            resolved: AtomicUsize::new(0),
            entered: AtomicUsize::new(0),
            probe: Mutex::new(None),
            observer: Mutex::new(None),
        });
        Arc::new(Self {
            tools,
            dispatch,
            owner: Mutex::new(None),
            setup_timeout_ms: None,
            admission_timeout_ms: None,
            results: Mutex::new(vec![]),
            hold_first_response,
            first_response_entered: tokio::sync::Notify::new(),
            first_response_release: tokio::sync::Semaphore::new(0),
            first_response_held: AtomicBool::new(false),
            first_requests: AtomicUsize::new(0),
            around_first_request: Mutex::new(None),
            fresh_finds: Mutex::new(std::collections::VecDeque::new()),
            fresh_release: tokio::sync::Semaphore::new(0),
            fresh_served: Mutex::new(std::collections::HashMap::new()),
        })
    }
    /// Have the original's model make `count` fresh Finds, in order, one in
    /// each next model call of the same turn, each once released
    /// ([`Self::release_fresh_find`]). Their call IDs extend the first
    /// Find's: `{CALL}-fresh-{n}`. A request Core prepares again for the
    /// same model operation is the same model call: it is served the same
    /// fresh Find, with no second release.
    pub(super) fn arm_fresh_finds(&self, count: usize) {
        self.fresh_finds
            .lock()
            .unwrap()
            .extend((1..=count).map(|n| format!("{CALL}-fresh-{n}")));
    }
    /// The fresh Find a model call is served, with its release state: the
    /// next armed one the first time, then the same one for each attempt
    /// Core prepares again for that model operation.
    fn fresh_for(&self, operation: Option<String>) -> Option<(String, Arc<AtomicBool>)> {
        let mut served = self.fresh_served.lock().unwrap();
        if let Some(fresh) = operation
            .as_ref()
            .and_then(|operation| served.get(operation))
        {
            return Some(fresh.clone());
        }
        let fresh = (
            self.fresh_finds.lock().unwrap().pop_front()?,
            Arc::new(AtomicBool::new(false)),
        );
        if let Some(operation) = operation {
            served.insert(operation, fresh.clone());
        }
        Some(fresh)
    }
    /// Run `around` once, around the provider's handling of the original's
    /// first model request: it is given that handling and runs it. A
    /// control uses it to have the first request refused before any
    /// response (an owner change in progress while the provider prepares
    /// it), so that Core prepares the same model operation again.
    pub(super) fn around_first_request(
        &self,
        around: impl FnOnce(&mut dyn FnMut()) + Send + 'static,
    ) {
        assert!(
            self.around_first_request
                .lock()
                .unwrap()
                .replace(Box::new(around))
                .is_none()
        );
    }
    /// The requests prepared so far for the first model operation: one,
    /// and one more for each time Core prepared it again.
    pub(super) fn first_requests(&self) -> usize {
        self.first_requests.load(Ordering::SeqCst)
    }
    /// Let the next armed fresh Find be made.
    pub(super) fn release_fresh_find(&self) {
        self.fresh_release.add_permits(1);
    }
    pub(super) fn tools(&self) -> InstalledAcquisitionTools {
        self.tools.clone()
    }
    pub(super) fn dispatcher(&self) -> Arc<dyn AgentToolDispatcher> {
        self.dispatch.clone()
    }
    pub(super) fn retain_owner(&self, owner: Arc<InstalledAcquisition>) {
        assert!(Arc::ptr_eq(&owner.tool(), &self.tools.acquisition_tool()));
        assert!(self.owner.lock().unwrap().replace(owner).is_none());
    }
    // Durable fixture teardown calls this only after its actual close joins.
    // Drop our retained acquisition owner, never native or source-owned state.
    pub(super) fn release_owner_after_close(&self) {
        let owner = self
            .owner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        drop(owner);
    }
    pub(super) fn provider(self: &Arc<Self>, inner: Arc<dyn LlmClient>) -> Arc<dyn LlmClient> {
        Arc::new(AcquisitionResponse {
            inner,
            script: self.clone(),
            first: Mutex::new(None),
        })
    }
}

/// Forward every native dispatcher seam unchanged. Counting is outside the real
/// immutable leaf, which remains wrapped by the native bundle registration.
struct ObservedLeaf {
    inner: Arc<dyn AgentToolDispatcher>,
    resolved: AtomicUsize,
    entered: AtomicUsize,
    probe: Mutex<Option<Arc<dyn FindDispatchProbe>>>,
    observer: Mutex<Option<Arc<dyn DispatchObserver>>>,
}
#[async_trait]
impl AgentToolDispatcher for ObservedLeaf {
    fn tools(&self) -> Arc<[Arc<meerkat_core::ToolDef>]> {
        self.inner.tools()
    }
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }
    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }
    fn tool_mutation_class(&self, name: &str) -> meerkat_core::ToolMutationClass {
        self.inner.tool_mutation_class(name)
    }
    fn live_bridge_effect_kind(&self, name: &str) -> meerkat_core::LiveBridgeEffectKind {
        self.inner.live_bridge_effect_kind(name)
    }
    fn review_entry_support(
        &self,
        name: &str,
    ) -> meerkat_core::approval::review::ReviewEntrySupport {
        self.inner.review_entry_support(name)
    }
    fn execution_binding_epoch(&self, name: &str) -> u64 {
        self.inner.execution_binding_epoch(name)
    }
    fn execution_binding_fingerprint(
        &self,
        name: &str,
    ) -> Result<
        meerkat_core::EphemeralToolBindingFingerprint,
        meerkat_core::ToolExecutionResolutionError,
    > {
        self.inner.execution_binding_fingerprint(name)
    }
    fn resolve_execution_plan(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        resolution: &meerkat_core::ToolExecutionResolutionContext,
    ) -> Result<meerkat_core::ResolvedToolExecutionPlan, meerkat_core::ToolExecutionResolutionError>
    {
        let plan = self
            .inner
            .resolve_execution_plan(call, context, resolution)?;
        self.resolved.fetch_add(1, Ordering::SeqCst);
        Ok(plan)
    }
    fn validate_resolved_execution_plan(
        &self,
        call: ToolCallView<'_>,
        resolution: &meerkat_core::ToolExecutionResolutionContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<(), meerkat_core::ToolExecutionResolutionError> {
        self.inner
            .validate_resolved_execution_plan(call, resolution, plan)
    }
    fn pending_catalog_sources(&self) -> Arc<[String]> {
        self.inner.pending_catalog_sources()
    }
    async fn dispatch(
        &self,
        call: ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        self.inner.dispatch(call).await
    }
    async fn dispatch_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        let probe = self.probe.lock().unwrap().clone();
        if let Some(probe) = probe {
            probe.inspect(call, context).await;
        }
        let observer = self.observer.lock().unwrap().clone();
        observe_dispatch(
            self.inner.dispatch_with_context(call, context),
            observer,
            call.id,
        )
        .await
    }
    async fn dispatch_resolved_with_context(
        &self,
        call: ToolCallView<'_>,
        context: &ToolDispatchContext,
        plan: &meerkat_core::ResolvedToolExecutionPlan,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        let probe = self.probe.lock().unwrap().clone();
        if let Some(probe) = probe {
            probe.inspect(call, context).await;
        }
        let observer = self.observer.lock().unwrap().clone();
        observe_dispatch(
            self.inner
                .dispatch_resolved_with_context(call, context, plan),
            observer,
            call.id,
        )
        .await
    }
    async fn poll_external_updates(&self) -> meerkat_core::agent::ExternalToolUpdate {
        self.inner.poll_external_updates().await
    }
    fn external_tool_surface_snapshot(&self) -> Option<meerkat_core::ExternalToolSurfaceSnapshot> {
        self.inner.external_tool_surface_snapshot()
    }
    fn capabilities(&self) -> meerkat_core::agent::DispatcherCapabilities {
        self.inner.capabilities()
    }
    fn bind_ops_lifecycle(
        self: Arc<Self>,
        registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
        session: SessionId,
    ) -> Result<meerkat_core::agent::BindOutcome, meerkat_core::agent::OpsLifecycleBindError> {
        // The actual acquisition leaf has no lifecycle state to bind. Forward
        // its refusal rather than inventing a successful fixture binding.
        assert!(!self.inner.capabilities().ops_lifecycle);
        self.inner.clone().bind_ops_lifecycle(registry, session)
    }
    fn completion_enrichment(
        &self,
    ) -> Option<Arc<dyn meerkat_core::completion_feed::CompletionEnrichmentProvider>> {
        self.inner.completion_enrichment()
    }
    fn bind_mcp_server_lifecycle_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::McpServerLifecycleHandle>,
    ) {
        self.inner.bind_mcp_server_lifecycle_handle(handle);
    }
    fn bind_external_tool_surface_handle(
        &self,
        handle: Arc<dyn meerkat_core::handles::ExternalToolSurfaceHandle>,
    ) {
        self.inner.bind_external_tool_surface_handle(handle);
    }
}

// Observation only. The wrapper owns the exact inner future and drops it
// before reporting cancellation; no witness, result or authority is supplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DispatchEnd {
    Dropped,
    Returned,
}
pub(super) trait DispatchObserver: Send + Sync {
    fn ended(&self, call: &str, end: DispatchEnd);
}
struct ObservedDispatch<'a, T> {
    inner: Option<std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>>,
    observer: Option<Arc<dyn DispatchObserver>>,
    call: String,
    returned: bool,
}
impl<T> std::future::Future for ObservedDispatch<'_, T> {
    type Output = T;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<T> {
        let this = self.get_mut();
        match this.inner.as_mut().unwrap().as_mut().poll(cx) {
            std::task::Poll::Pending => std::task::Poll::Pending,
            std::task::Poll::Ready(value) => {
                this.returned = true;
                drop(this.inner.take());
                if let Some(observer) = &this.observer {
                    observer.ended(&this.call, DispatchEnd::Returned);
                }
                std::task::Poll::Ready(value)
            }
        }
    }
}
impl<T> Drop for ObservedDispatch<'_, T> {
    fn drop(&mut self) {
        drop(self.inner.take());
        if !self.returned
            && let Some(observer) = &self.observer
        {
            observer.ended(&self.call, DispatchEnd::Dropped);
        }
    }
}
fn observe_dispatch<'a, T>(
    future: impl std::future::Future<Output = T> + Send + 'a,
    observer: Option<Arc<dyn DispatchObserver>>,
    call: &str,
) -> ObservedDispatch<'a, T> {
    ObservedDispatch {
        inner: Some(Box::pin(future)),
        observer,
        call: call.into(),
        returned: false,
    }
}

struct AcquisitionResponse {
    inner: Arc<dyn LlmClient>,
    script: Arc<Script>,
    // The model operation of the first request prepared through this
    // provider, the original's first model call, once that request came.
    // The inner `None` is a first request that carried no authorization:
    // no later request can be told to be the same model call.
    first: Mutex<Option<Option<String>>>,
}
#[async_trait]
impl LlmClient for AcquisitionResponse {
    async fn prepare_controller_credential(&self) -> Result<(), meerkat_core::auth::AuthError> {
        self.inner.prepare_controller_credential().await
    }
    fn plain_model_route(
        &self,
        model: &str,
    ) -> Result<PlainModelRoute, meerkat_core::ControllerFactsUnavailable> {
        self.inner.plain_model_route(model)
    }
    fn controller_model_selection(&self) -> Option<ControllerModelSelection> {
        self.inner.controller_model_selection()
    }
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        self.inner.project_replay_messages(messages)
    }
    fn stream<'a>(&'a self, request: &'a LlmRequest) -> LlmStream<'a> {
        self.inner.stream(request)
    }
    fn stream_prepared<'a>(&'a self, request: &'a PreparedLlmRequest) -> LlmStream<'a> {
        let operation = request
            .authorization()
            .map(|authorization| authorization.operation_id().to_string());
        // The first Find is the response to the original's first model call,
        // served by model operation like the fresh ones. Core prepares a
        // request again for the same model operation when its attempt was
        // refused before any response: an owner change of the work's own
        // publication (the first input's custody settling, another
        // original's binding) met while the provider prepared it is a
        // refusal to rebuild, which Core waits out and rebuilds. That
        // attempt is the same model call and makes the same first Find; a
        // script that served the Find to the first physical request only
        // answered the rebuilt one with the plain answer, and the turn
        // completed with no Find.
        let first = {
            let mut first = self.first.lock().unwrap();
            match first.as_ref() {
                None => {
                    *first = Some(operation.clone());
                    true
                }
                Some(served) => operation.is_some() && *served == operation,
            }
        };
        if first {
            self.script.first_requests.fetch_add(1, Ordering::SeqCst);
        }
        // A fresh Find armed for a later model call of the original's turn,
        // served by model operation; a helper's request (it offers the setup
        // report) never makes one.
        let original = !request
            .request()
            .tools
            .iter()
            .any(|tool| tool.name == meerkat_toolkit::setup::SETUP_REPORT);
        let fresh = if first || !original {
            None
        } else {
            self.script.fresh_for(operation)
        };
        if !first {
            // Each of the turn's Find results, its first and its fresh ones,
            // once, in the order the model first sees them.
            let mut captured = self.script.results.lock().unwrap();
            for message in request.request().messages.iter() {
                if let Message::ToolResults { results, .. } = message {
                    for result in results {
                        if result.tool_use_id.starts_with(CALL)
                            && !captured
                                .iter()
                                .any(|seen| seen.tool_use_id == result.tool_use_id)
                        {
                            captured.push(result.clone());
                        }
                    }
                }
            }
        }
        // The underlying provider still consumes native authorization, checks
        // currentness, and records physical model entry/outcome for every call.
        let around = if first {
            self.script.around_first_request.lock().unwrap().take()
        } else {
            None
        };
        let stream = match around {
            Some(around) => {
                let mut stream = None;
                around(&mut || stream = Some(self.inner.stream_prepared(request)));
                stream.expect("the control ran the first request's handling")
            }
            None => self.inner.stream_prepared(request),
        };
        let (call, released) = match (first, fresh) {
            (true, _) => (CALL.to_owned(), None),
            (false, Some((fresh, released))) => (fresh, Some(released)),
            (false, None) => return stream,
        };
        let script = self.script.clone();
        Box::pin(
            futures::stream::once(async move {
                if first
                    && script.hold_first_response
                    && !script.first_response_held.swap(true, Ordering::SeqCst)
                {
                    // Hold only physical scripted output. Native authorization and
                    // input admission remain on their ordinary owner paths.
                    script.first_response_entered.notify_one();
                    script
                        .first_response_release
                        .acquire()
                        .await
                        .unwrap()
                        .forget();
                }
                if let Some(released) = released
                    && !released.load(Ordering::SeqCst)
                {
                    script.fresh_release.acquire().await.unwrap().forget();
                    released.store(true, Ordering::SeqCst);
                }
                stream.map(move |event| {
                    event.map(|event| match event {
                LlmEvent::TextDelta { .. } => LlmEvent::ToolCallComplete {
                    id: call.clone(),
                    name: crate::FIND_AND_INSTALL.into(),
                    args: serde_json::json!({"request":"Find a tool for this original request"}),
                    meta: None,
                },
                LlmEvent::Done {
                    outcome: LlmDoneOutcome::Success { .. },
                } => LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(StopReason::ToolUse),
                },
                other => other,
            })
                })
            })
            .flatten(),
        )
    }
    fn provider(&self) -> Provider {
        self.inner.provider()
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        self.inner.health_check().await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn controller_only_original_denies_enrolled_acquisition_in_its_real_turn() {
    let script = Script::new();
    let fixture = Box::pin(FirstFixture::new_selected_acquisition(
        true,
        false,
        false,
        None,
        Some(script.clone()),
    ))
    .await;
    let checked = std::panic::AssertUnwindSafe(tokio::time::timeout(
        WAIT,
        Box::pin(async {
            let owner = script
                .owner
                .lock()
                .unwrap()
                .clone()
                .expect("the exact leaf has a retained installed owner");
            owner.require_native_runtime().unwrap();
            let scope = toolkit_store::StoreScope {
                realm: fixture.scope.realm.clone(),
                owner: format!("toolkit/acquisition/{}", fixture.scope.owner),
            };
            assert!(
                fixture
                    .store
                    .list_records(&scope, None, 10)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(matches!(fixture.binding().await, Ok(None)));
            assert_eq!(fixture.inputs().await, Ok(0));
            let first = fixture.submit().await;
            fixture.finish(&first).await.unwrap();
            let association = fixture.binding().await.unwrap().unwrap();
            assert!(crate::original_ingress::controller_only_basis(
                &association.candidate().authority_basis
            ));
            assert_eq!(
                association
                    .candidate()
                    .authority_basis
                    .grant_lineages()
                    .count(),
                0
            );
            assert_eq!(association.candidate().controller_grant_lineage.len(), 2);
            let results = script.results.lock().unwrap().clone();
            assert_eq!(
                results.len(),
                1,
                "actual native feedback is required: {results:?}"
            );
            assert!(results[0].is_error, "{results:?}");
            let payload: serde_json::Value =
                serde_json::from_str(&results[0].text_content()).unwrap();
            // Core certifies this denial, met before the Find's effect, as not
            // dispatched: the model reads tool_invoked false.
            let mut expected = meerkat_core::ToolError::AuthorizationRefused {
                refusal: meerkat_core::OperationRefused::new(
                    meerkat_core::OperationRefusalKind::Denied,
                ),
            }
            .to_error_payload();
            expected["data"]["tool_invoked"] = serde_json::json!(false);
            assert_eq!(
                payload, expected,
                "must be the native operation denial, not surface/parser/owner unavailability"
            );
            assert!(
                script.dispatch.resolved.load(Ordering::SeqCst) > 0,
                "real leaf resolution must be reached"
            );
            assert_eq!(
                script.dispatch.entered.load(Ordering::SeqCst),
                0,
                "no acquisition leaf body entry"
            );
            assert_eq!(
                fixture.model_requests(),
                2,
                "denial must return to the same native controller turn"
            );
            assert_eq!(fixture.inputs().await, Ok(1));
            assert!(
                fixture
                    .store
                    .list_records(&scope, None, 10)
                    .await
                    .unwrap()
                    .is_empty(),
                "no canonical acquisition/helper work"
            );
            // The deployment scope also holds the application service tool
            // policy's own record; count the source events only.
            let sources = fixture
                .store
                .list_records(&fixture.scope, None, 10)
                .await
                .unwrap()
                .into_iter()
                .filter(|record| record.data.schema == "toolkit.authenticated-source-event")
                .count();
            assert_eq!(
                sources, 1,
                "only the original A exists, with no helper/B source"
            );
            let replay = fixture.submit().await;
            fixture.finish(&replay).await.unwrap();
            let (
                Ok(PrivateOriginalSubmission::Admitted {
                    input_id: first_id,
                    turn_ticket: first_ticket,
                    deduplicated: false,
                    source_settlement: PrivateSourceSettlement::FreshAcceptancePromoted,
                    ..
                }),
                Ok(PrivateOriginalSubmission::Admitted {
                    input_id: replay_id,
                    turn_ticket: replay_ticket,
                    deduplicated: true,
                    source_settlement: PrivateSourceSettlement::RetryWithdrawn,
                    ..
                }),
            ) = (&first, &replay)
            else {
                panic!(
                    "canonical input and replay observations required: {} / {}",
                    submission_context(&first),
                    submission_context(&replay)
                );
            };
            assert_eq!(first_id, replay_id);
            // Native tickets track deliveries; replay retains one canonical input.
            assert!(first_ticket.is_some());
            assert!(replay_ticket.is_some());
            assert_eq!(fixture.inputs().await, Ok(1));
            assert_eq!(
                fixture.model_requests(),
                2,
                "replay must not run the tool or model again"
            );
            assert_eq!(script.dispatch.entered.load(Ordering::SeqCst), 0);
            assert!(
                fixture
                    .store
                    .list_records(&scope, None, 10)
                    .await
                    .unwrap()
                    .is_empty()
            );
            assert!(matches!(fixture.binding().await, Ok(Some(saved)) if saved == association));
        }),
    ))
    .catch_unwind()
    .await;
    // The same native runtime is joined on both success and assertion failure.
    let cleanup = fixture.shutdown().await;
    assert!(cleanup.is_ok(), "{cleanup:?}");
    match checked {
        Ok(Ok(())) => {}
        Ok(Err(_)) => panic!("controller-only acquisition turn control timed out"),
        Err(payload) => std::panic::resume_unwind(payload),
    }
}

#[path = "controller_only_acquisition_tests/context_transfer_tests.rs"]
mod context_transfer_tests;
