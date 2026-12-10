//! The JSON-RPC host's monitor route under the host's limit on a session's
//! running operations.
//!
//! The route builds a job manager of its own for the session, with a shell
//! configuration of its own, and counts in the session's registry. The
//! session's limit is the host's, the one its agent factory holds: the route
//! must judge a monitor by that number, as the session's own tools do, and
//! not by the shell configuration's default.

use super::*;
use meerkat_client::{LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_tools::builtin::shell::{
    JobQueueScope, MonitorStartOptions, ShellCapacityRefusal, ShellHostLimits,
};

/// Bound on one step of the row: it only turns a hang into a failure.
const STEP: Duration = Duration::from_secs(20);
/// The realm of the row's stores.
const REALM: &str = "monitor-route-shell-limit";

/// Answers every request with one line of text.
struct OneLine;

#[async_trait::async_trait]
impl LlmClient for OneLine {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> std::pin::Pin<
        Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>,
    > {
        let usage = meerkat_core::TurnUsage::host_declared(
            meerkat_core::Provider::Anthropic,
            &request.model,
            Default::default(),
        );
        Box::pin(futures::stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "materialized".into(),
                meta: None,
            }),
            Ok(LlmEvent::UsageUpdate { usage }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A host whose factory holds a session limit of one operation: the route
/// starts one monitor and refuses a second, by the session's limit of 1, with
/// nothing stored for it. The shell configuration's own default of 10 would
/// have started both.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rpc_hosts_monitor_route_judges_by_the_hosts_session_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        temp.path(),
        REALM,
        Some(meerkat_store::RealmBackend::Sqlite),
        None,
    )
    .await
    .expect("open the realm");
    let project = temp.path().join("project");
    std::fs::create_dir_all(&project).expect("project dir");
    let mut limits = ShellHostLimits::default();
    limits.max_concurrent_processes = 1;
    let factory = AgentFactory::new(temp.path().join("sessions"))
        .runtime_root(temp.path().join("runtime"))
        .project_root(&project)
        .shell(true)
        .with_shell_limits(limits);
    let mut config = Config::default();
    config.shell.program = "sh".to_string();
    config.shell.security_mode = meerkat_core::types::SecurityMode::Unrestricted;
    let runtime = Arc::new(
        SessionRuntime::new(
            factory,
            config,
            4,
            persistence,
            crate::router::NotificationSink::noop(),
        )
        .expect("compose the RPC session runtime"),
    );
    runtime.set_realm_context(
        Some(meerkat_core::connection::RealmId::parse(REALM).expect("realm id")),
        None,
        None,
    );
    let model: Arc<dyn LlmClient> = Arc::new(OneLine);
    runtime.set_default_llm_client(Some(Arc::clone(&model)));
    let session_id = runtime
        .create_session(
            AgentBuildConfig {
                llm_client_override: Some(Arc::clone(&model)),
                ..AgentBuildConfig::new("claude-sonnet-4-5")
            },
            None,
            None,
            Vec::new(),
        )
        .await
        .expect("create the session");
    let (event_tx, mut event_rx) = mpsc::channel(256);
    let drain = tokio::spawn(async move { while event_rx.recv().await.is_some() {} });
    tokio::time::timeout(
        STEP,
        runtime.start_turn(
            &session_id,
            "materialize".into(),
            event_tx,
            None,
            None,
            None,
            None,
        ),
    )
    .await
    .expect("the turn answers")
    .expect("materialize the session");
    let _ = drain.await;

    let manager = runtime
        .monitor_job_manager_for_session(&session_id)
        .await
        .expect("the host's monitor manager");
    let first = tokio::time::timeout(
        STEP,
        manager.spawn_monitor_for_call(
            "while [ ! -e release ]; do sleep 0.05; done",
            None,
            30,
            "route-monitor-1",
            MonitorStartOptions::default(),
        ),
    )
    .await
    .expect("the first start answers")
    .expect("the first monitor takes the session's one place");
    let second = tokio::time::timeout(
        STEP,
        manager.spawn_monitor_for_call(
            "true",
            None,
            30,
            "route-monitor-2",
            MonitorStartOptions::default(),
        ),
    )
    .await
    .expect("the second start answers");
    std::fs::write(project.join("release"), "").expect("release the first monitor");
    let Err(refused) = second else {
        panic!(
            "the host's limit of one operation per session must refuse a second monitor on the \
             route; it started beside {first}"
        );
    };
    let refusal = ShellCapacityRefusal::of(&refused)
        .unwrap_or_else(|| panic!("the refusal is the limit's: {refused}"));
    assert_eq!(
        (refusal.scope, refusal.limit),
        (JobQueueScope::Session, 1),
        "{refusal}"
    );
    let stored = runtime
        .job_store
        .list_for_origin(REALM, &session_id, usize::MAX)
        .await
        .expect("list the session's jobs");
    assert_eq!(
        stored.len(),
        1,
        "the refused monitor stored nothing: {stored:?}"
    );

    runtime.shutdown().await;
}
