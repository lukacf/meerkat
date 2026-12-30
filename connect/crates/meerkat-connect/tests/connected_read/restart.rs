//! Exercise the configured read across abrupt host loss. Only Core's stores
//! and the saved transcript cross the boundary. Marker files synchronize
//! the test and never inform the runtime about a decision or grant.
use super::*;
use std::{fs, os::unix::process::ExitStatusExt, path::Path};
use tokio::process::Command;

const CHILD: &str = "CONNECT_TEST_STOP_AFTER";

async fn interrupt(root: &Path, point: &str) {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        "restart::configured_read_survives_process_loss",
        "--nocapture",
    ])
    .env_clear()
    .env(CHILD, point)
    .env("HOME", root)
    .env("RUST_MIN_STACK", "16777216")
    .current_dir(root)
    .kill_on_drop(true);
    if let Some(python) = std::env::var_os("CONNECT_FIXTURE_PYTHON") {
        cmd.env("CONNECT_FIXTURE_PYTHON", python);
    }
    let mut child = cmd.spawn().unwrap();
    let ready = root.join(format!("reached-{point}"));
    tokio::time::timeout(Duration::from_secs(30), async {
        while !ready.exists() {
            if let Some(status) = child.try_wait().unwrap() {
                panic!("host exited before {point}: {status}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        child.start_kill().unwrap();
        assert_eq!(
            child.wait().await.unwrap().signal(),
            Some(nix::libc::SIGKILL)
        );
    })
    .await
    .unwrap_or_else(|_| panic!("host timed out at {point}"));
}

impl Fixture<'_> {
    // The external scripted model picks up at the corresponding prompt.
    async fn configured(&self, step: usize) -> DynAgent {
        let mut next = self.build(Scenario::Configured);
        next.agent_llm_client_override = Some(Arc::new(Script {
            step: AtomicUsize::new(step),
            scenario: Scenario::Configured,
        }));
        next.mcp_servers = vec![peer_config(self.root)];
        next.wait_for_mcp = true;
        if step != 0 {
            next.resume_session = Some(
                serde_json::from_slice(&fs::read(self.root.join("transcript")).unwrap()).unwrap(),
            );
        }
        next.external_tools = Some(Arc::new(
            McpReadRequests::configured(&self.bindings, vec![launch_read()]).unwrap(),
        ));
        AgentFactory::new(self.root)
            .with_mcp_stdio_launch_profile(McpStdioLaunchProfile::trusted_host())
            .mcp_call_context_provider(Arc::new(LaunchReads))
            .build_agent(next, &Config::default())
            .await
            .unwrap()
    }

    fn decision(&self) -> StoredDecision {
        // An executed request is no longer on the pending list.
        let id = meerkat_core::approval::decision::DecisionId::new(
            fs::read_to_string(self.root.join("original-id")).unwrap(),
        )
        .unwrap();
        self.decisions.get(&id).unwrap()
    }

    fn save(&self, agent: &DynAgent) {
        fs::write(
            self.root.join("transcript"),
            serde_json::to_vec(agent.session()).unwrap(),
        )
        .unwrap();
    }

    fn stop_here(&self, point: &str) -> ! {
        fs::write(self.root.join(format!("reached-{point}")), []).unwrap();
        loop {
            std::thread::park();
        }
    }
}

async fn host(root: &Path, point: &str) {
    let session: SessionId =
        serde_json::from_slice(&fs::read(root.join("session")).unwrap()).unwrap();
    let fixture = Fixture::open(root, session.clone()).await;
    let subject = ToolGrantSubject::session(session);
    match point {
        "request" => {
            let mut agent = fixture.configured(0).await;
            fixture.assert_dormant();
            let held = fixture.request(&mut agent).await.unwrap();
            fixture.assert_dormant();
            fs::write(root.join("original-id"), held.decision_id.as_str()).unwrap();
            fixture.save(&agent);
            fixture.stop_here(point);
        }
        "approval" => {
            let mut agent = fixture.configured(6).await;
            let repeat: Value = serde_json::from_str(&turn(&mut agent, "Ask again").await).unwrap();
            let held = fixture.decision();
            assert_eq!(repeat["phase"], DecisionPhase::Open.as_str());
            assert_eq!(repeat["request_id"], held.decision_id.as_str());
            assert_eq!(repeat["joined"], true);
            assert_eq!(
                fixture
                    .machine
                    .list_tool_grant_requests(&fixture.decisions, &subject, false)
                    .unwrap()
                    .len(),
                1
            );
            fixture.save(&agent);
            approve(&fixture.decisions, &held, &fixture.host);
            fixture.stop_here(point);
        }
        "issuance" => {
            assert!(
                fixture
                    .machine
                    .list_tool_grants(&subject, None)
                    .await
                    .unwrap()
                    .grants
                    .is_empty()
            );
            fixture.execute(&fixture.decision()).await;
            fixture.assert_dormant();
            fixture.stop_here(point);
        }
        "revocation" => {
            let held = fixture.decision();
            assert_eq!(held.state.phase, DecisionPhase::Executed);
            let mut agent = fixture.configured(8).await;
            fixture.assert_started_once();
            fixture.assert_no_calls();
            assert_eq!(turn(&mut agent, "Read").await, "3 tickets");
            // Deliberately leave a transcript from before revocation.
            fixture.save(&agent);
            fixture.revoke(&held).await;
            fixture.stop_here(point);
        }
        "verify" => {
            let held = fixture.decision();
            let mut agent = fixture.configured(10).await;
            assert_read_refused(&mut agent).await;
            assert_eq!(turn(&mut agent, "Check after rebuilding").await, "closed");
            fixture.assert_started_once();
            assert_eq!(fs::read_to_string(root.join("calls")).unwrap(), "today\n");
            let grants = fixture
                .machine
                .list_tool_grants(&subject, None)
                .await
                .unwrap();
            assert_eq!(grants.grants.len(), 1);
            assert_eq!(
                grants.grants[0].record.grant_id,
                ToolGrantId::approved(&held.decision_id)
            );
            assert_eq!(
                grants.grants[0].status,
                meerkat_runtime::tool_grant::ToolGrantStatus::Revoked
            );
        }
        _ => panic!("unexpected checkpoint"),
    }
}

#[tokio::test]
async fn configured_read_survives_process_loss() {
    if let Ok(point) = std::env::var(CHILD) {
        return host(&std::env::current_dir().unwrap(), &point).await;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("session"),
        serde_json::to_vec(&SessionId::new()).unwrap(),
    )
    .unwrap();
    for point in ["request", "approval", "issuance", "revocation"] {
        interrupt(root, point).await;
    }
    host(root, "verify").await;
}
