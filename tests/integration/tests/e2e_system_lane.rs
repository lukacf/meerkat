use meerkat_integration_tests::e2e_lanes::run_named_suite;
use std::sync::OnceLock;
use tokio::sync::Mutex;

fn system_lane_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

macro_rules! system_suite {
    ($name:ident, $suite:literal) => {
        #[tokio::test(flavor = "current_thread")]
        #[ignore = "lane:e2e-system"]
        async fn $name() {
            let _guard = system_lane_lock().lock().await;
            run_named_suite($suite)
                .await
                .unwrap_or_else(|error| panic!("{error}"));
        }
    };
}

system_suite!(e2e_system_cli_init_snapshot, "cli-init-snapshot");
system_suite!(e2e_system_cli_mob_host_daemon, "cli-mob-host-daemon");
system_suite!(e2e_system_cli_mob_verbs, "cli-mob-verbs");
system_suite!(e2e_system_cli_mob_run_custody, "cli-mob-run-custody");
system_suite!(e2e_system_cli_resume_tools, "cli-resume-tools");
system_suite!(e2e_system_cli_export_atif, "cli-export-atif");
system_suite!(e2e_system_cli_mcp_pending_resume, "cli-mcp-pending-resume");
system_suite!(e2e_system_cli_realm_mcp_servers, "cli-realm-mcp-servers");
system_suite!(
    e2e_system_cli_realm_mcp_access_ceiling,
    "cli-realm-mcp-access-ceiling"
);
system_suite!(
    e2e_system_cli_realm_mcp_ceiling_invocation,
    "cli-realm-mcp-ceiling-invocation"
);
system_suite!(
    e2e_system_cli_realm_mcp_original_session_restart,
    "cli-realm-mcp-original-session-restart"
);
system_suite!(
    e2e_system_cli_realm_mcp_installation_per_agent,
    "cli-realm-mcp-installation-per-agent"
);
system_suite!(
    e2e_system_cli_realm_mcp_per_agent_grant,
    "cli-realm-mcp-per-agent-grant"
);
system_suite!(
    e2e_system_rpc_mcp_original_session_attachment,
    "rpc-mcp-original-session-attachment"
);
system_suite!(
    e2e_system_cli_realm_mcp_missing_tool_call_local,
    "cli-realm-mcp-missing-tool-call-local"
);
system_suite!(
    e2e_system_cli_realm_mcp_review_rule,
    "cli-realm-mcp-review-rule"
);
system_suite!(
    e2e_system_rpc_mcp_sign_out_unpublishes,
    "rpc-mcp-sign-out-unpublishes"
);
system_suite!(
    e2e_system_rpc_mcp_other_realm_no_credential,
    "rpc-mcp-other-realm-no-credential"
);
system_suite!(
    e2e_system_rpc_job_end_wakes_starting_agent,
    "rpc-job-end-wakes-starting-agent"
);
system_suite!(
    e2e_system_rpc_host_started_job_end_starts_no_run,
    "rpc-host-started-job-end-starts-no-run"
);
system_suite!(
    e2e_system_rpc_host_monitor_end_leaves_own_job_end_its_turn,
    "rpc-host-monitor-end-leaves-own-job-end-its-turn"
);
system_suite!(
    e2e_system_rpc_client_turn_leaves_own_job_end_its_turn,
    "rpc-client-turn-leaves-own-job-end-its-turn"
);
system_suite!(e2e_system_rest_resume_metadata, "rest-resume-metadata");
system_suite!(
    e2e_system_cli_capabilities_and_config,
    "cli-capabilities-and-config"
);
system_suite!(
    e2e_system_cli_mobpack_pack_inspect_validate,
    "cli-mobpack-pack-inspect-validate"
);
system_suite!(e2e_system_cli_wasm_surface_gate, "cli-wasm-surface-gate");
system_suite!(
    e2e_system_cli_wasm_forbidden_capability,
    "cli-wasm-forbidden-capability"
);
system_suite!(
    e2e_system_sqlite_shared_realm_rpc_rest_rpc,
    "sqlite-shared-realm-rpc-rest-rpc"
);
system_suite!(
    e2e_system_sqlite_shared_realm_cli_rpc_cli,
    "sqlite-shared-realm-cli-rpc-cli"
);
system_suite!(
    e2e_system_sqlite_shared_realm_cli_rest_cli,
    "sqlite-shared-realm-cli-rest-cli"
);
system_suite!(
    e2e_system_workgraph_shared_realm_observability,
    "workgraph-shared-realm-observability"
);
system_suite!(
    e2e_system_realm_config_inheritance,
    "realm-config-inheritance"
);
