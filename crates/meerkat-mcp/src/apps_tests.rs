//! MCP Apps wire contract through an actual rmcp HTTP server and native router.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use crate::apps::{MCP_APP_RESOURCE_MIME_TYPE, MCP_APPS_EXTENSION, McpAppInvocation};
use futures::FutureExt;
use meerkat_core::tool_application::ToolApplicationResolution;
use meerkat_core::{
    SessionId, ToolApplicationOperation, ToolApplicationRequest, ToolDispatchContext,
};
use rmcp::model::{
    CallToolRequestParams, CallToolResult, InitializeRequestParams, InitializeResult,
    ListResourcesResult, ListToolsResult, PaginatedRequestParams, ReadResourceRequestParams,
    ReadResourceResult, ServerCapabilities, ServerInfo,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::json;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicBool;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const LIMIT: Duration = Duration::from_secs(10);
const APP_URI: &str = "ui://fixture/view.html";
const OTHER_URI: &str = "ui://fixture/other.html";

fn wire_result(name: &str) -> Value {
    json!({
        "content": [{"type":"text","text":format!("Visible {name}")}],
        "structuredContent": {"version":1,"rows":[{"id":"row-a","value":7}]},
        "_meta": {"io.example/private":{"token":"host-only-secret"}},
        "isError": name == "refresh"
    })
}

fn wire_resource(uri: &str) -> Value {
    json!({"contents":[{
        "uri":uri,"mimeType":MCP_APP_RESOURCE_MIME_TYPE,
        "text":"<!doctype html><title>Native fixture</title><p>Fixture view</p>",
        "_meta":{"ui":{"csp":{"connectDomains":["wss://stream.example.test"]}}}
    }]})
}

#[derive(Clone)]
struct Server {
    initializations: Arc<Mutex<Vec<Value>>>,
    calls: Arc<Mutex<Vec<Value>>>,
    reads: Arc<Mutex<Vec<String>>>,
    resource_lists: Arc<AtomicUsize>,
    block_reads: Arc<AtomicBool>,
    block_reads_after_call: Arc<AtomicBool>,
    read_entered: Arc<Semaphore>,
    read_release: Arc<Semaphore>,
    /// The metadata of every tool result, in place of the fixture's own.
    result_meta: Arc<Mutex<Option<Value>>>,
}

impl Default for Server {
    fn default() -> Self {
        Self {
            initializations: Default::default(),
            calls: Default::default(),
            reads: Default::default(),
            resource_lists: Default::default(),
            block_reads: Default::default(),
            block_reads_after_call: Default::default(),
            read_entered: Arc::new(Semaphore::new(0)),
            read_release: Arc::new(Semaphore::new(0)),
            result_meta: Default::default(),
        }
    }
}

impl ServerHandler for Server {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .build(),
        )
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        self.initializations
            .lock()
            .unwrap()
            .push(serde_json::to_value(&request).unwrap());
        context.peer.set_peer_info(request);
        Ok(self.get_info())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        // The launch tool is model-only: owning a view does not make a tool
        // callable from that view. The action tool is deliberately app-only.
        Ok(serde_json::from_value(json!({"tools":[
            {"name":"display","description":"Open the view","inputSchema":{"type":"object"},
             "_meta":{"ui":{"resourceUri":APP_URI,"visibility":["model"]}}},
            {"name":"refresh","description":"Refresh from the app","inputSchema":{"type":"object"},
             "_meta":{"ui":{"visibility":["app"]}}},
            {"name":"default_audience","description":"Both audiences by default","inputSchema":{"type":"object"}},
            {"name":"hidden","description":"Hidden from both audiences","inputSchema":{"type":"object"},
             "_meta":{"ui":{"visibility":[]}}}
        ]})).unwrap())
    }

    async fn list_resources(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        self.resource_lists.fetch_add(1, Ordering::SeqCst);
        Ok(ListResourcesResult::default())
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResult, ErrorData> {
        self.reads.lock().unwrap().push(request.uri.clone());
        if request.uri != APP_URI && request.uri != OTHER_URI {
            return Err(ErrorData::invalid_params("unknown fixture resource", None));
        }
        if self.block_reads.load(Ordering::SeqCst) {
            self.read_entered.add_permits(1);
            self.read_release.acquire().await.unwrap().forget();
        }
        Ok(serde_json::from_value(wire_resource(&request.uri)).unwrap())
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        self.calls
            .lock()
            .unwrap()
            .push(json!({"name":request.name,"arguments":request.arguments}));
        if self.block_reads_after_call.load(Ordering::SeqCst) {
            self.block_reads.store(true, Ordering::SeqCst);
        }
        let mut result = wire_result(&request.name);
        if let Some(meta) = self.result_meta.lock().unwrap().clone() {
            result["_meta"] = meta;
        }
        Ok(serde_json::from_value(result).unwrap())
    }
}

struct Fixture {
    server: Server,
    config: McpServerConfig,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Fixture {
    async fn start() -> Self {
        let server = Server::default();
        let stop = CancellationToken::new();
        let mut config = StreamableHttpServerConfig::default();
        config.stateful_mode = false;
        config.json_response = true;
        config.cancellation_token = stop.child_token();
        let handler = server.clone();
        let service = StreamableHttpService::new(
            move || Ok(handler.clone()),
            Arc::new(LocalSessionManager::default()),
            config,
        );
        let app = axum::Router::new().nest_service("/mcp", service);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let stopping = stop.clone();
        let task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(stopping.cancelled_owned())
                .await
        });
        let mut config = McpServerConfig::streamable_http(
            "apps-fixture",
            format!("http://{address}/mcp"),
            Default::default(),
        );
        config
            .tool_names
            .insert("display".into(), "workspace_display".into());
        config
            .tool_names
            .insert("refresh".into(), "workspace_refresh".into());
        Self {
            server,
            config,
            stop,
            task,
        }
    }

    async fn router(&self, apps: bool) -> McpRouter {
        let mut router = McpRouter::new_with_surface_handle_and_stdio_profile(
            Arc::new(meerkat_runtime::RuntimeExternalToolSurfaceHandle::ephemeral()),
            crate::McpStdioLaunchProfile::trusted_host(),
        );
        if apps {
            router = router
                .with_client_service_factory(Arc::new(crate::apps::McpAppsClientServiceFactory));
        }
        tokio::time::timeout(LIMIT, router.add_server(self.config.clone()))
            .await
            .unwrap()
            .unwrap();
        router
    }

    async fn finish(self, result: std::thread::Result<()>) {
        self.server.read_release.add_permits(8);
        self.stop.cancel();
        let joined = tokio::time::timeout(LIMIT, self.task).await;
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
        joined.unwrap().unwrap().unwrap();
    }
}

struct Ingress(AtomicBool);

#[derive(Default)]
struct ResourceAudit {
    observations: Arc<Mutex<Vec<meerkat_core::authorization::OperationObservation>>>,
    lease_drops: Arc<AtomicUsize>,
    lease_observation_counts: Arc<Mutex<Vec<usize>>>,
    oversized_metadata: bool,
    preparation_entered: Option<Arc<Semaphore>>,
    preparation_release: Option<Arc<Semaphore>>,
}

struct ResourceDecision {
    audit: Arc<Mutex<Vec<meerkat_core::authorization::OperationObservation>>>,
    binding: meerkat_core::authorization::PreparedAuthorizationBinding,
}

impl meerkat_core::authorization::WorkAuthorization for ResourceAudit {
    fn prepare(
        &self,
        binding: &meerkat_core::authorization::PreparedAuthorizationBinding,
    ) -> Result<
        Arc<dyn meerkat_core::authorization::PreparedOperationAuthorization>,
        meerkat_core::OperationAuthorizationError,
    > {
        assert!(matches!(
            binding.facts().operation,
            meerkat_core::authorization::AuthorizationOperation::Source(_)
        ));
        Ok(Arc::new(ResourceDecision {
            audit: self.observations.clone(),
            binding: binding.clone(),
        }))
    }
}

impl meerkat_core::authorization::PreparedOperationAuthorization for ResourceDecision {
    fn review_tier(&self) -> meerkat_core::OperationReviewTier {
        meerkat_core::OperationReviewTier::R1
    }

    fn check_current(
        &self,
        binding: &meerkat_core::authorization::PreparedAuthorizationBinding,
    ) -> Result<(), meerkat_core::OperationAuthorizationError> {
        assert!(self.binding.same_operation(binding));
        Ok(())
    }

    fn observe(
        &self,
        binding: &meerkat_core::authorization::PreparedAuthorizationBinding,
        observation: meerkat_core::authorization::OperationObservation,
    ) -> Result<(), meerkat_core::authorization::OperationObservationError> {
        assert!(self.binding.same_operation(binding));
        self.audit.lock().unwrap().push(observation);
        Ok(())
    }

    fn spend_at_entry(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
        Ok(())
    }
}

struct ResourceLease {
    drops: Arc<AtomicUsize>,
    observations: Arc<Mutex<Vec<meerkat_core::authorization::OperationObservation>>>,
    counts: Arc<Mutex<Vec<usize>>>,
}

impl Drop for ResourceLease {
    fn drop(&mut self) {
        self.counts
            .lock()
            .unwrap()
            .push(self.observations.lock().unwrap().len());
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl crate::McpCallContextProvider for ResourceAudit {
    async fn prepare(
        &self,
        _: crate::McpCallTarget<'_>,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<crate::McpCallContext>, crate::McpCallContextError> {
        Ok(None)
    }

    async fn prepare_resource(
        &self,
        _: crate::McpResourceTarget<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<crate::McpCallContext>, crate::McpCallContextError> {
        if let Some(entered) = &self.preparation_entered {
            entered.add_permits(1);
        }
        if let Some(release) = &self.preparation_release {
            release.acquire().await.unwrap().forget();
        }
        let metadata = if self.oversized_metadata {
            json!({"io.example/resource": "x".repeat(65536)})
        } else {
            json!({"io.example/resource": "resource-lease"})
        };
        Ok(Some(crate::McpCallContext::new(
            metadata.as_object().unwrap().clone(),
            ResourceLease {
                drops: self.lease_drops.clone(),
                observations: self.observations.clone(),
                counts: self.lease_observation_counts.clone(),
            },
        )))
    }

    fn resource_authorization_target(
        &self,
        target: crate::McpResourceTarget<'_>,
    ) -> Option<meerkat_core::OwnerQualifiedTarget> {
        Some(meerkat_core::OwnerQualifiedTarget {
            authority: meerkat_core::PrincipalRef::in_domain(
                meerkat_core::PrincipalKind::ServiceAccount,
                "resource-owner",
                meerkat_core::TrustDomainId::new("apps-test").unwrap(),
            )
            .unwrap(),
            namespace: Arc::from("mcp-resource"),
            id: Arc::from(target.uri),
        })
    }
}

fn resource_context(audit: &Arc<ResourceAudit>) -> ToolDispatchContext {
    context().with_work_authorization(Some(
        meerkat_core::authorization::WorkAuthorizationContext::new(
            audit.clone(),
            meerkat_core::exact_operation::OperationExecutionScope::Domain,
        ),
    ))
}

#[tokio::test]
async fn app_preload_cannot_discard_successful_tool_result_at_an_outer_deadline() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let result = AssertUnwindSafe(async {
        // Any UI read after the effect starts will remain pending. The same
        // declared resource is available for standard preloading before entry.
        fixture
            .server
            .block_reads_after_call
            .store(true, Ordering::SeqCst);
        let arguments = serde_json::value::to_raw_value(&json!({})).unwrap();
        let returned = tokio::time::timeout(
            Duration::from_secs(2),
            router.dispatch_with_context(
                ToolCallView {
                    id: "original-call",
                    name: "workspace_display",
                    args: &arguments,
                },
                &context(),
            ),
        )
        .await
        .expect("optional UI IO must not discard the known successful tool result")
        .unwrap()
        .result;
        let invocation: McpAppInvocation =
            serde_json::from_value(returned.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(invocation.result).unwrap(),
            wire_result("display")
        );
        assert_eq!(
            serde_json::to_value(invocation.resource.unwrap()).unwrap(),
            wire_resource(APP_URI)
        );
        assert_eq!(fixture.server.calls.lock().unwrap().len(), 1);
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI]);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
    })
    .catch_unwind()
    .await;
    fixture.server.read_release.add_permits(1);
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn app_resource_timeout_returns_through_native_outcome_and_releases_lease() {
    use meerkat_core::authorization::{OperationObservation, OperationObservedOutcome};
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let original = dispatch(&router, "workspace_display", json!({})).await;
    let invocation: McpAppInvocation =
        serde_json::from_value(original.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
    let audit = Arc::new(ResourceAudit::default());
    let router = router.with_call_context_provider(audit.clone());
    let result = AssertUnwindSafe(async {
        fixture.server.block_reads.store(true, Ordering::SeqCst);
        let context = resource_context(&audit);
        let mut read = Box::pin(router.read_app_resource(
            "workspace_display",
            &invocation.registration,
            &invocation.tool,
            OTHER_URI,
            &context,
        ));
        tokio::select! {
            _ = &mut read => panic!("read completed before server admission"),
            permit = fixture.server.read_entered.acquire() => permit.unwrap().forget(),
            () = tokio::time::sleep(LIMIT) => panic!("read never reached server"),
        }
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 0);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            1
        );
        assert!(matches!(
            audit.observations.lock().unwrap().as_slice(),
            [OperationObservation::Entry(
                meerkat_core::OperationEntryBoundary::McpResourceRead
            )]
        ));
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(16)).await;
        tokio::time::resume();
        let failure = tokio::time::timeout(LIMIT, read)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(failure, McpError::ToolCallFailed { .. }));
        assert!(matches!(
            audit.observations.lock().unwrap().as_slice(),
            [
                OperationObservation::Entry(meerkat_core::OperationEntryBoundary::McpResourceRead),
                OperationObservation::Outcome(OperationObservedOutcome::SourceReadUnavailable),
            ]
        ));
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 1);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
        // The local timeout does not claim the remote finished. Let its actual
        // server handler settle only after checking local failure and cleanup.
        fixture.server.read_release.add_permits(1);
    })
    .catch_unwind()
    .await;
    fixture.server.read_release.add_permits(1);
    router.shutdown().await;
    fixture.finish(result).await;
}

/// A response that arrives after the read timed out is dropped: the lease
/// the timeout released is not released again, nothing is observed twice,
/// and nothing stays in flight.
#[tokio::test]
async fn app_resource_response_after_timeout_is_dropped_and_leases_once() {
    use meerkat_core::authorization::{OperationObservation, OperationObservedOutcome};
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let original = dispatch(&router, "workspace_display", json!({})).await;
    let invocation: McpAppInvocation =
        serde_json::from_value(original.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
    let audit = Arc::new(ResourceAudit::default());
    let router = router.with_call_context_provider(audit.clone());
    let result = AssertUnwindSafe(async {
        fixture.server.block_reads.store(true, Ordering::SeqCst);
        let context = resource_context(&audit);
        let mut read = Box::pin(router.read_app_resource(
            "workspace_display",
            &invocation.registration,
            &invocation.tool,
            OTHER_URI,
            &context,
        ));
        tokio::select! {
            _ = &mut read => panic!("read completed before server admission"),
            permit = fixture.server.read_entered.acquire() => permit.unwrap().forget(),
            () = tokio::time::sleep(LIMIT) => panic!("read never reached server"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(16)).await;
        tokio::time::resume();
        let failure = tokio::time::timeout(LIMIT, read)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(failure, McpError::ToolCallFailed { .. }));
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 1);

        // The server answers late; the answer goes nowhere.
        fixture.server.read_release.add_permits(1);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 1, "released once");
        assert!(matches!(
            audit.observations.lock().unwrap().as_slice(),
            [
                OperationObservation::Entry(meerkat_core::OperationEntryBoundary::McpResourceRead),
                OperationObservation::Outcome(OperationObservedOutcome::SourceReadUnavailable),
            ]
        ));
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
    })
    .catch_unwind()
    .await;
    fixture.server.read_release.add_permits(1);
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn app_resource_outer_cancellation_observes_unavailable_before_lease_release() {
    use meerkat_core::authorization::{OperationObservation, OperationObservedOutcome};
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let original = dispatch(&router, "workspace_display", json!({})).await;
    let invocation: McpAppInvocation =
        serde_json::from_value(original.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
    let audit = Arc::new(ResourceAudit::default());
    let router = router.with_call_context_provider(audit.clone());
    let result = AssertUnwindSafe(async {
        fixture.server.block_reads.store(true, Ordering::SeqCst);
        let context = resource_context(&audit);
        let mut read = Box::pin(router.read_app_resource(
            "workspace_display",
            &invocation.registration,
            &invocation.tool,
            OTHER_URI,
            &context,
        ));
        tokio::select! {
            _ = &mut read => panic!("read completed before server admission"),
            permit = fixture.server.read_entered.acquire() => permit.unwrap().forget(),
            () = tokio::time::sleep(LIMIT) => panic!("read never reached server"),
        }
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 0);
        drop(read);
        assert!(matches!(
            audit.observations.lock().unwrap().as_slice(),
            [
                OperationObservation::Entry(meerkat_core::OperationEntryBoundary::McpResourceRead),
                OperationObservation::Outcome(OperationObservedOutcome::SourceReadUnavailable),
            ]
        ));
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 1);
        assert_eq!(*audit.lease_observation_counts.lock().unwrap(), [2]);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
        fixture.server.read_release.add_permits(1);
    })
    .catch_unwind()
    .await;
    fixture.server.read_release.add_permits(1);
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn app_resource_preparation_deadline_refuses_without_entry() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let original = dispatch(&router, "workspace_display", json!({})).await;
    let invocation: McpAppInvocation =
        serde_json::from_value(original.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
    let entered = Arc::new(Semaphore::new(0));
    let release = Arc::new(Semaphore::new(0));
    let audit = Arc::new(ResourceAudit {
        preparation_entered: Some(entered.clone()),
        preparation_release: Some(release),
        ..ResourceAudit::default()
    });
    let router = router.with_call_context_provider(audit.clone());
    let result = AssertUnwindSafe(async {
        let context = resource_context(&audit);
        let mut read = Box::pin(router.read_app_resource(
            "workspace_display",
            &invocation.registration,
            &invocation.tool,
            OTHER_URI,
            &context,
        ));
        tokio::select! {
            _ = &mut read => panic!("read skipped preparation"),
            permit = entered.acquire() => permit.unwrap().forget(),
            () = tokio::time::sleep(LIMIT) => panic!("preparation never started"),
        }
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(16)).await;
        tokio::time::resume();
        let failure = tokio::time::timeout(LIMIT, read)
            .await
            .unwrap()
            .unwrap_err();
        assert!(matches!(
            failure,
            McpError::CallContext(crate::McpCallContextError::Unavailable)
        ));
        assert!(audit.observations.lock().unwrap().is_empty());
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 0);
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI]);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn app_resource_pre_entry_refusal_does_not_fabricate_outcome() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let original = dispatch(&router, "workspace_display", json!({})).await;
    let invocation: McpAppInvocation =
        serde_json::from_value(original.host_metadata[MCP_APPS_EXTENSION].clone()).unwrap();
    let audit = Arc::new(ResourceAudit {
        oversized_metadata: true,
        ..ResourceAudit::default()
    });
    let router = router.with_call_context_provider(audit.clone());
    let result = AssertUnwindSafe(async {
        let result = router
            .read_app_resource(
                "workspace_display",
                &invocation.registration,
                &invocation.tool,
                OTHER_URI,
                &resource_context(&audit),
            )
            .await;
        assert!(matches!(
            result,
            Err(McpError::CallContext(crate::McpCallContextError::Denied))
        ));
        assert!(audit.observations.lock().unwrap().is_empty());
        assert_eq!(audit.lease_drops.load(Ordering::SeqCst), 1);
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI]);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

impl meerkat_core::ToolApplicationIngress for Ingress {
    fn revalidate(&self) -> Result<(), meerkat_core::OperationAuthorizationError> {
        self.0
            .load(Ordering::SeqCst)
            .then_some(())
            .ok_or(meerkat_core::OperationAuthorizationError::Unavailable)
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[tokio::test]
async fn app_resource_result_is_refused_if_viewer_admission_retires_during_io() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let result = AssertUnwindSafe(async {
        let original = dispatch(&router, "workspace_display", json!({})).await;
        let invocation = &original.host_metadata[MCP_APPS_EXTENSION];
        fixture.server.block_reads.store(true, Ordering::SeqCst);
        let request = ToolApplicationRequest {
            tool_call_id: "original-call".into(),
            extension: MCP_APPS_EXTENSION.into(),
            operation: ToolApplicationOperation::ReadResource {
                uri: OTHER_URI.into(),
            },
        };
        let ingress = Arc::new(Ingress(AtomicBool::new(true)));
        let session = SessionId::new();
        let control = meerkat_core::ToolApplicationControlRequest::from_trusted_ingress(
            session.clone(),
            request.clone(),
            ingress.clone(),
        )
        .unwrap();
        let context = ToolDispatchContext::default()
            .with_runtime_identity(session, None)
            .with_tool_application_control(control);
        let (read, ()) = tokio::join!(
            tokio::time::timeout(
                LIMIT,
                router.resolve_tool_application(
                    "workspace_display",
                    &request,
                    invocation,
                    &context,
                )
            ),
            async {
                tokio::time::timeout(LIMIT, fixture.server.read_entered.acquire())
                    .await
                    .unwrap()
                    .unwrap()
                    .forget();
                ingress.0.store(false, Ordering::SeqCst);
                fixture.server.read_release.add_permits(1);
            }
        );
        assert!(
            read.unwrap().is_err(),
            "private resource must not escape retired admission"
        );
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI, OTHER_URI]);
        assert_eq!(
            router.external_tool_surface_snapshot().entries[0].inflight_call_count,
            0
        );
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

fn context() -> ToolDispatchContext {
    ToolDispatchContext::default().with_runtime_identity(SessionId::new(), None)
}

async fn dispatch(router: &McpRouter, name: &str, arguments: Value) -> ToolResult {
    let args = serde_json::value::to_raw_value(&arguments).unwrap();
    tokio::time::timeout(
        LIMIT,
        router.dispatch_with_context(
            ToolCallView {
                id: "original-call",
                name,
                args: &args,
            },
            &context(),
        ),
    )
    .await
    .unwrap()
    .unwrap()
    .result
}

async fn resolve(
    router: &McpRouter,
    invocation: &Value,
    operation: ToolApplicationOperation,
) -> Result<ToolApplicationResolution, ToolError> {
    tokio::time::timeout(
        LIMIT,
        router.resolve_tool_application(
            "workspace_display",
            &ToolApplicationRequest {
                tool_call_id: "original-call".into(),
                extension: MCP_APPS_EXTENSION.into(),
                operation,
            },
            invocation,
            &context(),
        ),
    )
    .await
    .unwrap()
}

fn resolved_value(resolution: ToolApplicationResolution) -> Value {
    match resolution {
        ToolApplicationResolution::Value(value) => value,
        _ => panic!("expected value"),
    }
}

fn refresh() -> ToolApplicationOperation {
    ToolApplicationOperation::CallTool {
        name: "refresh".into(),
        arguments: json!({"row":"row-a"}),
    }
}

#[tokio::test]
async fn apps_factory_advertises_standard_extension_while_headless_client_omits_it() {
    for apps in [false, true] {
        let fixture = Fixture::start().await;
        let router = fixture.router(apps).await;
        let result = AssertUnwindSafe(async {
            let observed = fixture.server.initializations.lock().unwrap();
            assert_eq!(observed.len(), 1);
            let extension = &observed[0]["capabilities"]["extensions"][MCP_APPS_EXTENSION];
            if apps {
                assert_eq!(
                    extension,
                    &json!({"mimeTypes":[MCP_APP_RESOURCE_MIME_TYPE]})
                );
            } else {
                assert!(extension.is_null());
            }
        })
        .catch_unwind()
        .await;
        router.shutdown().await;
        fixture.finish(result).await;
    }
}

#[tokio::test]
async fn ordinary_mcp_tools_do_not_retain_ui_carriers_or_private_metadata() {
    for apps in [false, true] {
        let fixture = Fixture::start().await;
        let router = fixture.router(apps).await;
        let result = AssertUnwindSafe(async {
            let result = dispatch(&router, "default_audience", json!({})).await;
            assert!(result.text_content().contains("Visible default_audience"));
            assert!(result.host_metadata.is_empty());
            assert!(
                !serde_json::to_string(&result)
                    .unwrap()
                    .contains("host-only-secret")
            );
            assert!(fixture.server.reads.lock().unwrap().is_empty());
            assert_eq!(fixture.server.calls.lock().unwrap().len(), 1);
        })
        .catch_unwind()
        .await;
        router.shutdown().await;
        fixture.finish(result).await;
    }
}

#[tokio::test]
async fn headless_tool_calls_do_not_capture_or_prefetch_unnegotiated_apps() {
    let fixture = Fixture::start().await;
    let router = fixture.router(false).await;
    let result = AssertUnwindSafe(async {
        let result = dispatch(&router, "workspace_display", json!({})).await;
        assert!(result.text_content().contains("Visible display"));
        assert!(result.host_metadata.is_empty());
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("host-only-secret")
        );
        assert!(fixture.server.reads.lock().unwrap().is_empty());
        assert_eq!(fixture.server.calls.lock().unwrap().len(), 1);
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn unnegotiated_connection_rejects_live_apps_even_with_an_exact_host_record() {
    let fixture = Fixture::start().await;
    let router = fixture.router(false).await;
    let result = AssertUnwindSafe(async {
        // Simulate an older retained record. Even exact physical registration
        // and standard UI metadata cannot opt this headless connection in.
        let connection = router
            .servers
            .get("apps-fixture")
            .unwrap()
            .connection
            .as_ref()
            .unwrap();
        let invocation = serde_json::to_value(McpAppInvocation {
            registration: crate::apps::McpAppRegistration::from_connection(connection),
            tool: connection.standard_tool("display").unwrap(),
            arguments: json!({}),
            result: serde_json::from_value(wire_result("display")).unwrap(),
            resource: Some(serde_json::from_value(wire_resource(APP_URI)).unwrap()),
        })
        .unwrap();
        let value = resolved_value(
            resolve(&router, &invocation, ToolApplicationOperation::Resolve)
                .await
                .unwrap(),
        );
        assert_eq!(value["canCallTools"], false);
        assert!(resolve(&router, &invocation, refresh()).await.is_err());
        assert!(
            resolve(
                &router,
                &invocation,
                ToolApplicationOperation::ReadResource {
                    uri: OTHER_URI.into()
                }
            )
            .await
            .is_err()
        );
        // Historical cached display remains a read of already retained data.
        let cached = resolved_value(
            resolve(
                &router,
                &invocation,
                ToolApplicationOperation::ReadResource {
                    uri: APP_URI.into(),
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(cached, wire_resource(APP_URI));
        assert!(fixture.server.calls.lock().unwrap().is_empty());
        assert!(fixture.server.reads.lock().unwrap().is_empty());
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn apps_discovery_retains_full_result_and_unlisted_declared_resource() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let result = AssertUnwindSafe(async {
        let tools = router.list_tools();
        let display = tools
            .iter()
            .find(|tool| tool.name.as_str() == "workspace_display")
            .unwrap();
        let refresh = tools
            .iter()
            .find(|tool| tool.name.as_str() == "workspace_refresh")
            .unwrap();
        let default = tools
            .iter()
            .find(|tool| tool.name.as_str() == "default_audience")
            .unwrap();
        assert!(display.audience.allows_model());
        assert!(!display.audience.allows_app());
        assert!(!refresh.audience.allows_model());
        assert!(refresh.audience.allows_app());
        assert!(default.audience.allows_model() && default.audience.allows_app());
        let hidden = tools
            .iter()
            .find(|tool| tool.name.as_str() == "hidden")
            .unwrap();
        assert!(!hidden.audience.allows_model() && !hidden.audience.allows_app());
        assert!(
            !serde_json::to_string(display)
                .unwrap()
                .contains("resourceUri")
        );

        let arguments = json!({"filter":"selected","version":1});
        let result = dispatch(&router, "workspace_display", arguments.clone()).await;
        assert!(result.text_content().contains("Visible display"));
        assert!(!result.text_content().contains("host-only-secret"));
        assert!(
            !serde_json::to_string(&result.content)
                .unwrap()
                .contains("host-only-secret")
        );
        let invocation = result.host_metadata.get(MCP_APPS_EXTENSION).unwrap();
        assert_eq!(invocation["result"], wire_result("display"));
        assert_eq!(invocation["arguments"], arguments);
        assert_eq!(invocation["tool"]["_meta"]["ui"]["resourceUri"], APP_URI);
        assert_eq!(invocation["resource"], wire_resource(APP_URI));
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI]);

        let cached = resolved_value(
            resolve(
                &router,
                invocation,
                ToolApplicationOperation::ReadResource {
                    uri: APP_URI.into(),
                },
            )
            .await
            .unwrap(),
        );
        assert_eq!(cached, wire_resource(APP_URI));
        assert_eq!(fixture.server.reads.lock().unwrap().len(), 1);
        let resolved = resolved_value(
            resolve(&router, invocation, ToolApplicationOperation::Resolve)
                .await
                .unwrap(),
        );
        assert_eq!(resolved["result"], wire_result("display"));
        assert_eq!(resolved["canCallTools"], true);
        assert_eq!(
            fixture.server.calls.lock().unwrap().len(),
            1,
            "view loading must not replay its tool"
        );
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn app_only_raw_action_resolves_canonical_route_for_native_dispatch() {
    let fixture = Fixture::start().await;
    let router = fixture.router(true).await;
    let result = AssertUnwindSafe(async {
        let original = dispatch(&router, "workspace_display", json!({})).await;
        let invocation = &original.host_metadata[MCP_APPS_EXTENSION];
        let ToolApplicationResolution::Call {
            name,
            binding,
            project_result,
        } = resolve(&router, invocation, refresh()).await.unwrap()
        else {
            panic!("expected call");
        };
        assert_eq!(name, "workspace_refresh");
        assert_eq!(binding.extension, MCP_APPS_EXTENSION);
        let payload: crate::apps::McpAppCallBinding =
            serde_json::from_value(binding.payload).unwrap();
        assert_eq!(payload.source_tool, "workspace_display");
        assert_eq!(payload.target, "refresh");
        assert_eq!(
            payload.invocation.registration,
            serde_json::from_value::<McpAppInvocation>(invocation.clone())
                .unwrap()
                .registration
        );
        // The Core runner owns attaching this private binding after native
        // admission. An ordinary leaf dispatch has no such binding and must
        // not acquire an app result carrier merely from the target audience.
        let result = dispatch(&router, &name, json!({"row":"row-a"})).await;
        assert!(result.host_metadata.is_empty());
        assert!(project_result(&result).is_err());
        assert!(result.is_error, "MCP tool errors remain tool errors");
        assert_eq!(
            fixture.server.calls.lock().unwrap()[1],
            json!({"name":"refresh","arguments":{"row":"row-a"}})
        );

        for forbidden in ["display", "hidden", "workspace_refresh", "missing"] {
            assert!(
                resolve(
                    &router,
                    invocation,
                    ToolApplicationOperation::CallTool {
                        name: forbidden.into(),
                        arguments: json!({}),
                    }
                )
                .await
                .is_err()
            );
        }
        assert_eq!(fixture.server.calls.lock().unwrap().len(), 2);
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

#[tokio::test]
async fn retired_or_replaced_physical_connection_cannot_receive_old_app_io() {
    let fixture = Fixture::start().await;
    let mut router = fixture.router(true).await;
    let result = AssertUnwindSafe(async {
        let original = dispatch(&router, "workspace_display", json!({})).await;
        let invocation = &original.host_metadata[MCP_APPS_EXTENSION];
        let original_registration = invocation["registration"].clone();
        assert!(resolve(&router, invocation, refresh()).await.is_ok());
        router.stage_remove("apps-fixture").unwrap();
        router.apply_staged().await.unwrap();
        router.progress_removals().await.unwrap();

        for replaced in [false, true] {
            if replaced {
                tokio::time::timeout(LIMIT, router.add_server(fixture.config.clone()))
                    .await
                    .unwrap()
                    .unwrap();
            }
            let resolved = resolved_value(
                resolve(&router, invocation, ToolApplicationOperation::Resolve)
                    .await
                    .unwrap(),
            );
            assert_eq!(resolved["canCallTools"], false);
            assert_eq!(resolved["result"], wire_result("display"));
            assert!(resolve(&router, invocation, refresh()).await.is_err());
            assert!(
                resolve(
                    &router,
                    invocation,
                    ToolApplicationOperation::ReadResource {
                        uri: OTHER_URI.into()
                    }
                )
                .await
                .is_err()
            );
            let archived = resolved_value(
                resolve(
                    &router,
                    invocation,
                    ToolApplicationOperation::ReadResource {
                        uri: APP_URI.into(),
                    },
                )
                .await
                .unwrap(),
            );
            assert_eq!(archived, wire_resource(APP_URI));
            assert_eq!(fixture.server.calls.lock().unwrap().len(), 1);
            assert_eq!(fixture.server.reads.lock().unwrap().len(), 1);
        }
        let fresh = dispatch(&router, "workspace_display", json!({})).await;
        let fresh = &fresh.host_metadata[MCP_APPS_EXTENSION];
        assert_ne!(fresh["registration"], original_registration);
        assert_eq!(
            fresh["tool"], invocation["tool"],
            "identical tool metadata is not connection custody"
        );
        assert!(resolve(&router, fresh, refresh()).await.is_ok());
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

/// Records the lease publication each prepared resource read's target names.
#[derive(Default)]
struct ResourcePublications(
    Mutex<
        Vec<(
            String,
            Option<meerkat_core::handles::CredentialLeasePublication>,
        )>,
    >,
);

#[async_trait]
impl crate::McpCallContextProvider for ResourcePublications {
    async fn prepare(
        &self,
        _: crate::McpCallTarget<'_>,
        _: ToolCallView<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<crate::McpCallContext>, crate::McpCallContextError> {
        Ok(None)
    }

    async fn prepare_resource(
        &self,
        target: crate::McpResourceTarget<'_>,
        _: &ToolDispatchContext,
    ) -> Result<Option<crate::McpCallContext>, crate::McpCallContextError> {
        self.0
            .lock()
            .unwrap()
            .push((target.uri.to_owned(), target.credential_publication));
        Ok(None)
    }
}

/// A resource read over an OAuth connection names the lease publication of
/// the credential its requests carry, as a call does: each read of the view
/// a tool declares (before the call) names the publication the connection's
/// credential owner states when the read is prepared.
#[tokio::test]
async fn resource_target_records_the_lease_publication_used() {
    use super::call_context_tests::{PublishingOwner, lease_publication};
    let fixture = Fixture::start().await;
    let reads = Arc::new(ResourcePublications::default());
    let owner = Arc::new(PublishingOwner::holding(Some(lease_publication(1))));
    let mut router = McpRouter::new_with_surface_handle_and_stdio_profile(
        Arc::new(meerkat_runtime::RuntimeExternalToolSurfaceHandle::ephemeral()),
        crate::McpStdioLaunchProfile::trusted_host(),
    )
    .with_client_service_factory(Arc::new(crate::apps::McpAppsClientServiceFactory))
    .with_mcp_auth(
        McpAuthMode::Stored,
        Some(owner.clone() as Arc<dyn McpAuthResolver>),
    )
    .with_call_context_provider(reads.clone());
    tokio::time::timeout(LIMIT, router.add_server(fixture.config.clone()))
        .await
        .unwrap()
        .unwrap();
    let result = AssertUnwindSafe(async {
        dispatch(&router, "workspace_display", json!({})).await;
        owner.publish(Some(lease_publication(2)));
        dispatch(&router, "workspace_display", json!({})).await;
        owner.publish(None);
        dispatch(&router, "workspace_display", json!({})).await;
        assert_eq!(
            *reads.0.lock().unwrap(),
            vec![
                (APP_URI.to_owned(), Some(lease_publication(1))),
                (APP_URI.to_owned(), Some(lease_publication(2))),
                (APP_URI.to_owned(), None),
            ],
            "each read's target names the publication its owner held when it was prepared"
        );
        assert_eq!(*fixture.server.reads.lock().unwrap(), [APP_URI; 3]);
    })
    .catch_unwind()
    .await;
    router.shutdown().await;
    fixture.finish(result).await;
}

/// A server that declares the apps extension decides what the host keeps
/// with its tool result: its definition, its result and its view. Host data
/// with a key that begins with `$serde_json::private::`, at any depth, is
/// not read back as it was written, so such a call is answered with a tool
/// error and nothing of the result is kept. The transport asks the server's
/// answer before it decodes it, so an answer whose metadata uses such a key
/// is refused there: the tool error is the fixed text that says this host
/// could not read the server's answer. That holds for the JSON layer's own
/// key alone too, whatever its string holds: the answer's bytes hold the
/// key. The tool ran once. A result whose metadata only resembles such a
/// key keeps its host data as before.
#[tokio::test]
async fn an_app_result_whose_host_data_uses_a_reserved_key_is_answered_with_a_tool_error() {
    /// What becomes of a result with the metadata of a case.
    #[derive(Clone, Copy, PartialEq)]
    enum Outcome {
        Refused,
        Kept,
    }

    for (case, meta, expected) in [
        (
            "the reserved key behind another key, deep in the metadata",
            json!({"io.example/private": {"!token": "host-only-secret", "$serde_json::private::RawValue": "{}"}}),
            Outcome::Refused,
        ),
        (
            "another key of the reserved namespace inside an array",
            json!({"io.example/private": [1, {"$serde_json::private::Other": "host-only-secret"}]}),
            Outcome::Refused,
        ),
        (
            "the bare namespace as a key of the metadata",
            json!({"$serde_json::private::": "host-only-secret"}),
            Outcome::Refused,
        ),
        (
            "the layer's own key alone, its string an object with the key behind another",
            json!({"$serde_json::private::RawValue": "{\"!token\":\"host-only-secret\",\"$serde_json::private::RawValue\":\"{}\"}"}),
            Outcome::Refused,
        ),
        (
            "keys and text that only resemble it",
            json!({
                "$serde_json": 1,
                "$serde_json::private": 2,
                "$SERDE_JSON::PRIVATE::RawValue": 3,
                "note": "$serde_json::private::RawValue"
            }),
            Outcome::Kept,
        ),
        (
            "the layer's own key alone, its string an ordinary object",
            json!({"$serde_json::private::RawValue": "{\"note\":\"read on the wire\"}"}),
            Outcome::Refused,
        ),
    ] {
        let fixture = Fixture::start().await;
        *fixture.server.result_meta.lock().unwrap() = Some(meta);
        let router = fixture.router(true).await;
        let result = AssertUnwindSafe(async {
            let args = serde_json::value::to_raw_value(&json!({})).unwrap();
            let outcome = tokio::time::timeout(
                LIMIT,
                router.dispatch_with_context(
                    ToolCallView {
                        id: "original-call",
                        name: "workspace_display",
                        args: &args,
                    },
                    &context(),
                ),
            )
            .await
            .unwrap();
            if expected == Outcome::Refused {
                let error = match outcome {
                    Err(error) => error,
                    Ok(outcome) => panic!(
                        "{case}: the call is answered with a tool error, not kept: {}",
                        serde_json::to_string(&outcome.result.host_metadata).unwrap()
                    ),
                };
                let said = error.to_string();
                assert!(
                    said.contains("could not read the server's answer"),
                    "{case}: the error is the transport's fixed text: {said}"
                );
                assert!(
                    !said.contains("host-only-secret")
                        && !said.contains("read on the wire")
                        && !said.contains("RawValue"),
                    "{case}: the error holds nothing of the host data: {said}"
                );
            } else {
                let result = outcome
                    .unwrap_or_else(|error| panic!("{case}: the result is kept: {error}"))
                    .result;
                assert!(
                    result.host_metadata.contains_key(MCP_APPS_EXTENSION),
                    "{case}: the host data is kept"
                );
            }
            assert_eq!(
                fixture.server.calls.lock().unwrap().len(),
                1,
                "{case}: the tool was called once"
            );
        })
        .catch_unwind()
        .await;
        router.shutdown().await;
        fixture.finish(result).await;
    }
}

/// How deep the arrays and objects of a JSON text nest.
fn nesting_of(text: &str) -> usize {
    let (mut open, mut deepest, mut in_string, mut escaped) = (0_usize, 0_usize, false, false);
    for byte in text.bytes() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                open += 1;
                deepest = deepest.max(open);
            }
            b']' | b'}' => open = open.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// An app result's host data is held to the bound as it is kept: in the map
/// of host data that holds it. Host data nested to the bound is kept. One
/// level more, the server's answer itself still nests within the bound, the
/// transport decodes it, and the router answers the call with a tool error
/// that names the bound. That answer is for a tool that ran: it says that
/// the result was not kept and that nothing is undone, in the words the loop
/// has for a result's host data, and does not call the run a failed
/// execution. Deeper, the answer nests past the bound and the transport
/// refuses it before it is decoded: the tool error is the fixed text that
/// says this host could not read the server's answer. Either way nothing of
/// the result is kept, and the tool ran once.
#[tokio::test]
async fn an_app_result_whose_host_data_nests_past_the_bound_is_answered_with_a_tool_error() {
    /// The deepest nesting of arrays and objects that is taken.
    const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

    /// Metadata whose arrays and objects nest `depth` deep.
    fn meta_nested(depth: usize) -> serde_json::Value {
        let mut value = json!("host-only-secret");
        for _ in 1..depth {
            value = serde_json::Value::Array(vec![value]);
        }
        json!({ "io.example/private": value })
    }

    /// What one call answers when the server's result carries `meta`: how
    /// deep the host data nests as it is kept with the result, or the tool
    /// error as a model reads it.
    async fn call_answering(case: &str, meta: serde_json::Value) -> Result<usize, String> {
        let fixture = Fixture::start().await;
        *fixture.server.result_meta.lock().unwrap() = Some(meta);
        let router = fixture.router(true).await;
        let mut seen = None;
        let result = AssertUnwindSafe(async {
            let args = serde_json::value::to_raw_value(&json!({})).unwrap();
            let outcome = tokio::time::timeout(
                LIMIT,
                router.dispatch_with_context(
                    ToolCallView {
                        id: "original-call",
                        name: "workspace_display",
                        args: &args,
                    },
                    &context(),
                ),
            )
            .await
            .unwrap();
            assert_eq!(
                fixture.server.calls.lock().unwrap().len(),
                1,
                "{case}: the tool was called once"
            );
            seen = Some(match outcome {
                Ok(outcome) => {
                    let host_data = &outcome.result.host_metadata;
                    assert!(
                        host_data.contains_key(MCP_APPS_EXTENSION),
                        "{case}: the host data is kept"
                    );
                    Ok(nesting_of(&serde_json::to_string(host_data).unwrap()))
                }
                Err(error) => Err(error.to_transcript_content()),
            });
        })
        .catch_unwind()
        .await;
        router.shutdown().await;
        fixture.finish(result).await;
        seen.expect("the call answered")
    }

    // The host data holds the server's metadata some levels down. A probe
    // well under the bound measures those levels.
    let probe = NESTING_BOUND / 2;
    let levels_around = call_answering("a probe", meta_nested(probe))
        .await
        .expect("the probe's host data is kept")
        - probe;

    let at_the_bound = NESTING_BOUND - levels_around;
    assert_eq!(
        call_answering("host data nested to the bound", meta_nested(at_the_bound)).await,
        Ok(NESTING_BOUND),
        "host data nested to the bound is kept"
    );

    // One level past the bound is the router's; deeper is the transport's.
    let names_the_bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");
    for (depth, says) in [
        (at_the_bound + 1, names_the_bound.as_str()),
        (at_the_bound + 2, "could not read the server's answer"),
        (at_the_bound + 14, "could not read the server's answer"),
    ] {
        let case = format!("host data nested {} deep", depth + levels_around);
        let said = match call_answering(&case, meta_nested(depth)).await {
            Err(said) => said,
            Ok(kept) => panic!(
                "{case}: the call is answered with a tool error; host data nested {kept} deep was kept"
            ),
        };
        assert!(said.contains(says), "{case}: the error says so: {said}");
        assert!(
            !said.contains("host-only-secret"),
            "{case}: the error holds nothing of the host data: {said}"
        );
        if depth == at_the_bound + 1 {
            // The router's answer, as a model reads it. The tool ran, so it
            // is not told a failed execution: it is told that the result
            // was not kept and that nothing is undone.
            let read: Value = serde_json::from_str(&said).expect("the tool error is JSON");
            assert_eq!(
                read,
                json!({
                    "error": "tool_error",
                    "message": format!(
                        "Tool result was not kept: its host data uses {names_the_bound}. \
                         This does not undo any entered tool execution."
                    ),
                }),
                "{case}: the answer for a tool that ran"
            );
        }
    }
}

/// The host data kept with an app tool's result holds the call's own
/// arguments: in the invocation, in the map of host data, two levels down.
/// The loop counts a call's arguments alone and takes them up to the bound,
/// so arguments within two levels of the bound would be taken, the tool
/// would run, and its result could then not be kept. Such a call is refused
/// before the tool is called and before its view is read: the answer is an
/// invalid-arguments tool error that names the fault and says that the tool
/// was not called, and it holds nothing of the arguments. Arguments that are
/// kept within the bound are taken as before, and the host data then nests
/// to the bound. A tool whose result carries no host data takes the same
/// arguments as before: the router has no check of its own for them.
#[tokio::test]
async fn an_app_call_is_refused_before_the_tool_runs_where_its_arguments_could_not_be_kept() {
    /// The deepest nesting of arrays and objects that is taken.
    const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;
    /// The levels the host data puts around a call's arguments.
    const LEVELS_AROUND: usize = 2;

    /// Arguments whose arrays and objects nest `depth` deep.
    fn arguments_nested(depth: usize) -> Value {
        let mut value = json!("argument-leaf");
        for _ in 1..depth {
            value = Value::Array(vec![value]);
        }
        json!({ "rows": value })
    }

    /// What one call of `tool` with `arguments` leaves: the answer (how
    /// deep the kept host data nests, none where the result carries none; or
    /// the tool error as a model reads it), how often the server was sent
    /// the call, and how often its view was read.
    async fn call_with(
        case: &str,
        tool: &str,
        arguments: Value,
    ) -> (Result<Option<usize>, Value>, usize, usize) {
        let fixture = Fixture::start().await;
        let router = fixture.router(true).await;
        let mut seen = None;
        let result = AssertUnwindSafe(async {
            let args = serde_json::value::to_raw_value(&arguments).unwrap();
            let outcome = tokio::time::timeout(
                LIMIT,
                router.dispatch_with_context(
                    ToolCallView {
                        id: "original-call",
                        name: tool,
                        args: &args,
                    },
                    &context(),
                ),
            )
            .await
            .unwrap();
            let answer = match outcome {
                Ok(outcome) => {
                    let host_data = &outcome.result.host_metadata;
                    Ok(host_data
                        .contains_key(MCP_APPS_EXTENSION)
                        .then(|| nesting_of(&serde_json::to_string(host_data).unwrap())))
                }
                Err(error) => Err(error.to_error_payload()),
            };
            seen = Some((
                answer,
                fixture.server.calls.lock().unwrap().len(),
                fixture.server.reads.lock().unwrap().len(),
            ));
        })
        .catch_unwind()
        .await;
        router.shutdown().await;
        fixture.finish(result).await;
        seen.unwrap_or_else(|| panic!("{case}: the call answered"))
    }

    // Kept within the bound: the tool runs once and the host data nests to
    // the bound, with the arguments two levels down in it.
    let at_the_bound = NESTING_BOUND - LEVELS_AROUND;
    let (answer, calls, _) = call_with(
        "arguments kept at the bound",
        "workspace_display",
        arguments_nested(at_the_bound),
    )
    .await;
    assert_eq!(
        (answer, calls),
        (Ok(Some(NESTING_BOUND)), 1),
        "arguments kept at the bound: the tool runs once and its host data is kept"
    );

    // Past the bound where they would be kept, and within it counted alone.
    let names_the_bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");
    for (case, arguments, names) in [
        (
            "arguments nested one level less than the bound",
            arguments_nested(NESTING_BOUND - 1),
            names_the_bound.as_str(),
        ),
        (
            "arguments nested to the bound",
            arguments_nested(NESTING_BOUND),
            names_the_bound.as_str(),
        ),
        (
            "arguments with a reserved key behind another key",
            json!({"rows": {"!note": "argument-leaf", "$serde_json::private::Other": 1}}),
            "a key that begins with `$serde_json::private::`",
        ),
    ] {
        let (answer, calls, reads) = call_with(case, "workspace_display", arguments).await;
        assert_eq!(
            (calls, reads),
            (0, 0),
            "{case}: the tool is not called and its view is not read; the answer was {answer:?}"
        );
        let read = match answer {
            Err(read) => read,
            Ok(kept) => panic!("{case}: the call is refused; host data was kept: {kept:?}"),
        };
        assert_eq!(read["error"], "invalid_arguments", "{case}: {read}");
        let said = read["message"].as_str().unwrap_or_default();
        assert!(
            said.contains(names) && said.contains("the tool was not called"),
            "{case}: the answer names the fault and says that the tool was not called: {read}"
        );
        assert!(
            !read.to_string().contains("argument-leaf"),
            "{case}: the answer holds nothing of the arguments: {read}"
        );
    }

    // A tool whose result carries no host data: the same arguments reach it.
    let (answer, calls, _) = call_with(
        "a tool without host data",
        "default_audience",
        arguments_nested(NESTING_BOUND),
    )
    .await;
    assert_eq!(
        (answer, calls),
        (Ok(None), 1),
        "a tool without host data takes arguments nested to the bound and runs once"
    );
}
