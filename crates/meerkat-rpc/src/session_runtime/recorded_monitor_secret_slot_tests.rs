//! A monitor recorded for a session whose shell commands receive a named
//! secret slot, met by the JSON-RPC host's own monitor manager. That manager
//! is built from the shell configuration alone and holds no slot, so it must
//! start nothing for such a record. It cannot know what the session is
//! granted either, so it leaves the record as it is, for the session's own
//! tools.

use super::*;
use base64::Engine as _;
use meerkat_client::{LlmDoneOutcome, LlmEvent, LlmRequest};

/// Bound on one step of the row: it only turns a hang into a failure.
const STEP: Duration = Duration::from_secs(20);
/// The realm of the row's stores.
const REALM: &str = "recorded-monitor-secret-slot";
/// The media type the shell stores a runner specification under.
const RUNNER_SPECIFICATION: &str = "application/vnd.meerkat.shell-runner+json";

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

/// The record of a monitor that was submitted for `session` and never
/// claimed, in the stored form of a session whose shell commands receive the
/// slot `ROW_SLOT`: the runner specification names the slot. Its script
/// writes `ran` when it starts.
async fn plant_monitor_recorded_under_a_slot(
    runtime: &SessionRuntime,
    session: &SessionId,
    ran: &std::path::Path,
) -> meerkat::JobId {
    let command = format!(
        "printf 'home:%s' \"${{HOME+set}}\" > '{ran}'; printf '%s\\n' '{{\"type\":\"complete\"}}'",
        ran = ran.display()
    );
    let specification = serde_json::json!({
        "command": command,
        "working_dir": ".",
        "placement": meerkat_core::ExecutionPlacement::new(
            None::<String>,
            None::<PathBuf>,
            std::iter::empty::<PathBuf>(),
            None::<String>,
        )
        .expect("placement"),
        "timeout_secs": 5,
        "monitor": {
            "protocol": meerkat_tools::builtin::shell::MonitorOutputProtocol::FramedJsonl,
            "limits": meerkat_tools::builtin::shell::MonitorProtocolLimits::default(),
            "delivery": meerkat::JobDeliveryKind::Record,
        },
        "secret_slots": ["ROW_SLOT"],
    });
    let stored = base64::engine::general_purpose::STANDARD
        .encode(serde_json::to_vec(&specification).expect("encode the specification"));
    let blob = runtime
        .blob_store()
        .put_artifact(RUNNER_SPECIFICATION, &stored)
        .await
        .expect("store the runner specification");
    let spec = meerkat::JobSpec::new(
        REALM,
        session.clone(),
        meerkat::ExecutionIntentId::from_string("intent:recorded-under-a-slot").expect("intent"),
        meerkat::InteractionLineageId::from_string("lineage:recorded-under-a-slot")
            .expect("lineage"),
        meerkat::ToolIdentity::new("monitor_start", "v2").expect("tool"),
        meerkat::RunnerIdentity::new("meerkat.monitor_script", "v1").expect("runner"),
        meerkat::RestartClass::Replayable,
        meerkat::CanonicalArgumentsHash::new(blob.blob_id.to_string()).expect("hash"),
        meerkat::JobSubmissionKey::new("recorded-under-a-slot").expect("submission key"),
    )
    .with_runner_specification_ref(
        meerkat::RunnerSpecificationRef::new(blob.blob_id.to_string()).expect("runner ref"),
    );
    runtime
        .detached_job_service()
        .submit(spec)
        .await
        .expect("submit the monitor's record")
        .job_id
}

/// The JSON-RPC host's monitor manager for a session is the one its
/// `monitors/start` and its cancel route use, and every use of it first
/// recovers the session's recorded monitors. It holds no secret slot. When
/// an operator starts a monitor of their own for the session, a recorded
/// monitor whose specification names a slot is therefore never started by
/// it: its script does not run and no attempt is claimed. The host's route
/// does not end the monitor either and writes no attention state: the
/// record stays exactly as it was, for the session's own tools, while the
/// operator's own monitor runs.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operators_start_on_the_rpc_host_never_starts_or_ends_a_monitor_recorded_under_a_secret_slot()
 {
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
    let factory = AgentFactory::new(temp.path().join("sessions"))
        .runtime_root(temp.path().join("runtime"))
        .project_root(&project)
        .shell(true);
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

    let ran = temp.path().join("monitor-ran");
    let job_id = plant_monitor_recorded_under_a_slot(&runtime, &session_id, &ran).await;

    let service = runtime.detached_job_service();
    let before = service
        .get(&job_id)
        .await
        .expect("read the record")
        .expect("the record");

    // An operator starts a monitor of their own for the session: the host's
    // route, whose manager first recovers the session's recorded monitors.
    let operator_ran = temp.path().join("operator-ran");
    let params = serde_json::value::to_raw_value(&serde_json::json!({
        "session_id": session_id.to_string(),
        "submission_key": "an-operators-monitor",
        "command": format!(
            "printf ran > '{}'; printf '%s\\n' '{{\"type\":\"complete\"}}'",
            operator_ran.display()
        ),
        "timeout_secs": 5,
        "restart_class": meerkat_contracts::JobRestartClass::NonResumable,
        "delivery": meerkat_contracts::JobDeliveryKind::Record,
    }))
    .expect("the operator's request");
    let response = crate::handlers::jobs::handle_monitor_start(
        Some(crate::protocol::RpcId::Num(1)),
        Some(&params),
        &runtime,
    )
    .await;
    assert!(
        response.error.is_none(),
        "the operator's monitors/start is answered: {:?}",
        response.error
    );
    tokio::time::timeout(STEP, async {
        while !operator_ran.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the operator's own monitor runs");

    // The same manager again, as the host's cancel route reaches it.
    let manager = runtime
        .monitor_job_manager_for_session(&session_id)
        .await
        .expect("the host's monitor manager");
    manager
        .list_jobs()
        .await
        .expect("the host's manager recovers the session's records");

    // A recovery claims what it starts before it returns: the recorded
    // monitor has no attempt, its script did not run, and the route wrote
    // nothing to its record (no end, no attention state).
    let after = service
        .get(&job_id)
        .await
        .expect("read the record")
        .expect("the record");
    assert!(
        after.attempt_count == before.attempt_count && !ran.exists(),
        "the host's manager started the recorded monitor: attempts {}, {:?}",
        after.attempt_count,
        std::fs::read_to_string(&ran)
    );
    assert_eq!(
        after, before,
        "the host's route leaves the record as it is, for the session's own tools"
    );

    runtime.shutdown().await;
}
