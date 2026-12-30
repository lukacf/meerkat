#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args,
    clippy::collapsible_if,
    clippy::redundant_clone,
    clippy::needless_raw_string_hashes,
    clippy::single_match,
    clippy::redundant_closure_for_method_calls,
    clippy::redundant_pattern_matching,
    clippy::ignored_unit_patterns,
    clippy::clone_on_copy,
    clippy::manual_assert,
    clippy::unwrap_in_result,
    clippy::useless_vec
)]
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use meerkat_meta::{
    DiscoverySpec, LifecycleStage, MetaConfig, ModuleCleanupPhase, ModuleConfig, ModuleHealthState,
    ProcessBoundaryError, RestartPolicy, RuntimeBoundaryError, RuntimeMutationError,
    RuntimeOptions, UnifiedEvent, start_meta_runtime_with_options,
};

fn shell_module(id: &str, script: &str, restart_policy: RestartPolicy) -> ModuleConfig {
    ModuleConfig {
        id: id.to_string(),
        command: "sh".to_string(),
        args: vec!["-c".to_string(), script.to_string()],
        restart_policy,
    }
}

fn forced_crash_then_ready_script(state_file: &Path, success_attempt: u32) -> String {
    let template = r#"attempt_file='__STATE_FILE__'; attempt=0; if [ -f "$attempt_file" ]; then attempt=$(cat "$attempt_file"); fi; attempt=$((attempt + 1)); echo "$attempt" > "$attempt_file"; if [ "$attempt" -lt __SUCCESS_ATTEMPT__ ]; then exit 1; fi; printf '%s\n' "{\"event_id\":\"evt-forced-crash\",\"source\":\"module\",\"timestamp_ms\":42,\"event\":{\"kind\":\"module\",\"module\":\"forced-crash\",\"event_type\":\"ready\",\"payload\":{\"attempt\":$attempt,\"pid\":$$}}}"; exec sleep 30"#;
    template
        .replace("__STATE_FILE__", &state_file.display().to_string())
        .replace("__SUCCESS_ATTEMPT__", &success_attempt.to_string())
}

fn forced_crash_config(script: &str) -> MetaConfig {
    MetaConfig {
        modules: vec![shell_module(
            "forced-crash",
            script,
            RestartPolicy::OnFailure,
        )],
        discovery: DiscoverySpec {
            namespace: "phase-d".to_string(),
            modules: vec!["forced-crash".to_string()],
        },
        pre_spawn: vec![],
    }
}

fn forced_crash_mutation_config(forced_script: &str, failing_script: &str) -> MetaConfig {
    MetaConfig {
        modules: vec![
            shell_module("forced-crash", forced_script, RestartPolicy::OnFailure),
            shell_module("always-fail", failing_script, RestartPolicy::OnFailure),
        ],
        discovery: DiscoverySpec {
            namespace: "phase-d-mutation".to_string(),
            modules: vec![],
        },
        pre_spawn: vec![],
    }
}

/// Each attempt records its pid at `<state file>.pid<attempt>` before its
/// ready line, so an attempt whose ready event is withheld is still found.
fn respawn_probe_script(state_file: &Path) -> String {
    let template = r#"attempt_file='__STATE_FILE__'; attempt=0; if [ -f "$attempt_file" ]; then attempt=$(cat "$attempt_file"); fi; attempt=$((attempt + 1)); echo "$attempt" > "$attempt_file"; echo "$$" > "$attempt_file.pid$attempt"; printf '{"event_id":"evt-respawn-%s","source":"module","timestamp_ms":52,"event":{"kind":"module","module":"respawn-probe","event_type":"ready","payload":{"attempt":%s,"pid":%s}}}\n' "$attempt" "$attempt" "$$"; exec sleep 30"#;
    template.replace("__STATE_FILE__", &state_file.display().to_string())
}

fn respawn_probe_pid(state_file: &Path, attempt: u32) -> i64 {
    let pid_file = PathBuf::from(format!("{}.pid{attempt}", state_file.display()));
    std::fs::read_to_string(&pid_file)
        .unwrap_or_else(|err| panic!("attempt {attempt} recorded no pid: {err}"))
        .trim()
        .parse()
        .expect("pid")
}

/// `kill -0` also succeeds for an unreaped zombie child of this test process,
/// so false means terminated and reaped.
fn running_or_unreaped(pid: i64) -> bool {
    Command::new("sh")
        .args(["-c", &format!("kill -0 {pid} 2>/dev/null")])
        .status()
        .expect("run kill -0")
        .success()
}

/// True only while `pid` has not exited: `ps` reports it in a state other
/// than `Z`, so an exited child that is still unreaped does not count.
fn running_not_exited(pid: i64) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("run ps");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let state = stdout.trim();
    output.status.success() && !state.is_empty() && !state.starts_with('Z')
}

fn respawn_probe_config(script: &str) -> MetaConfig {
    MetaConfig {
        modules: vec![shell_module("respawn-probe", script, RestartPolicy::Never)],
        discovery: DiscoverySpec {
            namespace: "phase-d-respawn".to_string(),
            modules: vec!["respawn-probe".to_string()],
        },
        pre_spawn: vec![],
    }
}

fn single_mutation_module_config(module_id: &str, script: &str) -> MetaConfig {
    MetaConfig {
        modules: vec![shell_module(module_id, script, RestartPolicy::Never)],
        discovery: DiscoverySpec {
            namespace: "phase-d-boundary".to_string(),
            modules: vec![],
        },
        pre_spawn: vec![],
    }
}

#[test]
fn phase_d_req_d_001_forced_crash_restart_policy_and_backoff_are_enforced() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("forced-crash-attempts.txt");
    let script = forced_crash_then_ready_script(&state_file, 3);

    let started = Instant::now();
    let mut runtime = start_meta_runtime_with_options(
        forced_crash_config(&script),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            on_failure_retry_budget: 2,
            supervisor_restart_backoff_ms: 120,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts after forced crash retries");
    let elapsed = started.elapsed();

    assert!(
        elapsed >= Duration::from_millis(220),
        "expected at least two restart backoffs (~240ms total), got {elapsed:?}"
    );

    let transitions = runtime
        .supervisor_report()
        .transitions
        .iter()
        .filter(|transition| transition.module_id == "forced-crash")
        .map(|transition| transition.to.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        transitions,
        vec![
            ModuleHealthState::Starting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Healthy,
        ]
    );

    let merged_events = runtime.merged_events();
    let module_payload = merged_events
        .iter()
        .find_map(|event| match &event.event {
            UnifiedEvent::Module(module_event) if module_event.module == "forced-crash" => {
                Some(module_event.payload.clone())
            }
            _ => None,
        })
        .expect("forced-crash ready event should be present");
    assert_eq!(module_payload["attempt"], 3);

    let pid = module_payload["pid"]
        .as_i64()
        .expect("module payload includes pid");

    let shutdown = runtime.shutdown();
    assert_eq!(shutdown.orphan_processes, 0);
    assert_eq!(
        shutdown.terminated_modules,
        vec!["forced-crash".to_string()]
    );

    let kill_status = Command::new("sh")
        .args(["-c", &format!("kill -0 {pid}")])
        .status()
        .expect("run kill -0");
    assert!(
        !kill_status.success(),
        "module process {pid} is still alive after shutdown"
    );
}

#[test]
fn phase_d_req_d_002_shutdown_lifecycle_is_clean_after_forced_crash_recovery() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("forced-crash-attempts.txt");
    let script = forced_crash_then_ready_script(&state_file, 3);
    let mut runtime = start_meta_runtime_with_options(
        forced_crash_config(&script),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            on_failure_retry_budget: 2,
            supervisor_restart_backoff_ms: 25,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts after retries");

    let shutdown = runtime.shutdown();
    assert_eq!(shutdown.orphan_processes, 0);
    assert_eq!(
        shutdown.terminated_modules,
        vec!["forced-crash".to_string()]
    );
    assert!(!runtime.is_running());
    assert!(runtime.loaded_modules().is_empty());

    let stages = runtime
        .lifecycle_events()
        .iter()
        .map(|event| event.stage.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        stages,
        vec![
            LifecycleStage::MobStarted,
            LifecycleStage::ModulesStarted,
            LifecycleStage::MergedStreamStarted,
            LifecycleStage::ShutdownRequested,
            LifecycleStage::ShutdownComplete,
        ]
    );
}

#[test]
fn phase_d_mutation_spawn_member_uses_supervisor_retry_backoff_and_transitions() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("forced-crash-mutation-attempts.txt");
    let forced_script = forced_crash_then_ready_script(&state_file, 3);
    let mut runtime = start_meta_runtime_with_options(
        forced_crash_mutation_config(&forced_script, "exit 1"),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            on_failure_retry_budget: 2,
            supervisor_restart_backoff_ms: 110,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts with no discovered modules");

    let started = Instant::now();
    runtime
        .spawn_member("forced-crash", Duration::from_secs(1))
        .expect("spawn member succeeds after retries");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(180),
        "spawn_member should include two restart backoffs, got {elapsed:?}"
    );

    let transitions = runtime
        .supervisor_report()
        .transitions
        .iter()
        .filter(|transition| transition.module_id == "forced-crash")
        .map(|transition| transition.to.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        transitions,
        vec![
            ModuleHealthState::Starting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Healthy,
        ]
    );

    let merged_events = runtime.merged_events();
    let payload = merged_events
        .iter()
        .find_map(|event| match &event.event {
            UnifiedEvent::Module(module_event) if module_event.module == "forced-crash" => {
                Some(module_event.payload.clone())
            }
            _ => None,
        })
        .expect("forced-crash ready event");
    assert_eq!(payload["attempt"], 3);

    let pid = payload["pid"].as_i64().expect("pid in payload");
    let shutdown = runtime.shutdown();
    assert_eq!(shutdown.orphan_processes, 0);
    let kill_status = Command::new("sh")
        .args(["-c", &format!("kill -0 {pid}")])
        .status()
        .expect("run kill -0");
    assert!(!kill_status.success(), "module process {pid} still alive");
}

#[test]
fn phase_d_mutation_spawn_member_failure_surfaces_error_warning_and_transitions() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("forced-crash-unused.txt");
    let forced_script = forced_crash_then_ready_script(&state_file, 3);
    let mut runtime = start_meta_runtime_with_options(
        forced_crash_mutation_config(&forced_script, "exit 1"),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            on_failure_retry_budget: 1,
            supervisor_restart_backoff_ms: 70,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts");

    let started = Instant::now();
    let error = runtime
        .spawn_member("always-fail", Duration::from_secs(1))
        .expect_err("spawn_member should fail after retry budget exhaustion");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(50),
        "spawn_member failure should include one restart backoff, got {elapsed:?}"
    );
    assert!(
        matches!(error, RuntimeMutationError::Runtime(_)),
        "expected runtime error, got {error:?}"
    );
    assert!(
        !runtime
            .loaded_modules()
            .contains(&"always-fail".to_string())
    );

    let transitions = runtime
        .supervisor_report()
        .transitions
        .iter()
        .filter(|transition| transition.module_id == "always-fail")
        .map(|transition| transition.to.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        transitions,
        vec![
            ModuleHealthState::Starting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Failed,
            ModuleHealthState::Stopped,
        ]
    );

    let warning_present = runtime.merged_events().iter().any(|event| {
        matches!(
            &event.event,
            UnifiedEvent::Module(module_event)
                if module_event.module == "always-fail"
                    && module_event.event_type == "supervisor.warning"
        )
    });
    assert!(
        warning_present,
        "supervisor.warning event should be emitted"
    );
    runtime.shutdown();
}

#[test]
fn phase_d_mutation_reconcile_uses_supervisor_and_propagates_partial_failure() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("forced-crash-reconcile-attempts.txt");
    let forced_script = forced_crash_then_ready_script(&state_file, 2);
    let mut runtime = start_meta_runtime_with_options(
        forced_crash_mutation_config(&forced_script, "exit 1"),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            on_failure_retry_budget: 1,
            supervisor_restart_backoff_ms: 45,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts");

    let started = Instant::now();
    let error = runtime
        .reconcile_modules(
            vec!["forced-crash".to_string(), "always-fail".to_string()],
            Duration::from_secs(1),
        )
        .expect_err("reconcile should fail when one module exhausts retry budget");
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(80),
        "reconcile should include supervisor backoff delays, got {elapsed:?}"
    );
    assert!(
        matches!(error, RuntimeMutationError::Runtime(_)),
        "expected runtime error, got {error:?}"
    );

    let loaded = runtime.loaded_modules();
    assert!(loaded.contains(&"forced-crash".to_string()));
    assert!(!loaded.contains(&"always-fail".to_string()));

    let forced_crash_transitions = runtime
        .supervisor_report()
        .transitions
        .iter()
        .filter(|transition| transition.module_id == "forced-crash")
        .map(|transition| transition.to.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        forced_crash_transitions,
        vec![
            ModuleHealthState::Starting,
            ModuleHealthState::Failed,
            ModuleHealthState::Restarting,
            ModuleHealthState::Healthy,
        ]
    );

    let fail_warning_present = runtime.merged_events().iter().any(|event| {
        matches!(
            &event.event,
            UnifiedEvent::Module(module_event)
                if module_event.module == "always-fail"
                    && module_event.event_type == "supervisor.warning"
        )
    });
    assert!(fail_warning_present);

    let forced_payload = runtime
        .merged_events()
        .iter()
        .find_map(|event| match &event.event {
            UnifiedEvent::Module(module_event) if module_event.module == "forced-crash" => {
                Some(module_event.payload.clone())
            }
            _ => None,
        })
        .expect("forced-crash ready payload present");
    let pid = forced_payload["pid"].as_i64().expect("pid");

    let shutdown = runtime.shutdown();
    assert_eq!(shutdown.orphan_processes, 0);
    let kill_status = Command::new("sh")
        .args(["-c", &format!("kill -0 {pid}")])
        .status()
        .expect("run kill -0");
    assert!(!kill_status.success(), "module process {pid} still alive");
}

#[test]
fn phase_d_respawn_terminate_failure_keeps_existing_child_tracked_and_aborts_swap() {
    let temp = tempfile::tempdir().expect("temp dir");
    let state_file = temp.path().join("respawn-attempts.txt");
    let script = respawn_probe_script(&state_file);
    let mut runtime = start_meta_runtime_with_options(
        respawn_probe_config(&script),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts");

    let initial_payload = runtime
        .merged_events()
        .iter()
        .find_map(|event| match &event.event {
            UnifiedEvent::Module(module_event) if module_event.module == "respawn-probe" => {
                Some(module_event.payload.clone())
            }
            _ => None,
        })
        .expect("initial respawn-probe payload");
    assert_eq!(initial_payload["attempt"], 1);
    let initial_pid = initial_payload["pid"].as_i64().expect("initial pid");
    assert_eq!(respawn_probe_pid(&state_file, 1), initial_pid);

    let error = runtime
        .spawn_member("respawn-probe", Duration::from_secs(1))
        .expect_err("respawn should fail when existing child termination fails");
    let message = match error {
        RuntimeMutationError::Runtime(RuntimeBoundaryError::Process(ProcessBoundaryError::Io(
            message,
        ))) => message,
        other => panic!("unexpected error shape: {other:?}"),
    };
    assert!(message.contains("failed to terminate existing child before respawn"));
    let history: Vec<_> = runtime
        .supervisor_report()
        .transitions
        .iter()
        .filter(|step| step.module_id == "respawn-probe")
        .map(|step| (step.to.clone(), step.attempt))
        .collect();
    assert_eq!(
        history,
        [
            (ModuleHealthState::Starting, 0),
            (ModuleHealthState::Healthy, 1),
            (ModuleHealthState::Starting, 0),
            (ModuleHealthState::Failed, 1),
            (ModuleHealthState::Stopped, 1),
        ],
        "a refused replacement cannot append a second healthy installation"
    );
    assert_eq!(runtime.loaded_modules(), vec!["respawn-probe".to_string()]);

    // Attempt 2 started; the refused swap keeps the original child running
    // and terminates and reaps the replacement.
    assert_eq!(
        std::fs::read_to_string(&state_file)
            .expect("attempt file")
            .trim(),
        "2",
        "the replacement attempt started"
    );
    let replacement_pid = respawn_probe_pid(&state_file, 2);
    assert_ne!(replacement_pid, initial_pid);
    assert!(
        running_not_exited(initial_pid),
        "the original child {initial_pid} keeps running after the refused swap"
    );
    assert!(
        !running_or_unreaped(replacement_pid),
        "the replacement {replacement_pid} is terminated and reaped when the swap is refused"
    );

    let merged_events = runtime.merged_events();
    assert!(
        !merged_events
            .iter()
            .any(|event| event.event_id == "evt-respawn-2"),
        "replacement event should not be inserted when swap is aborted"
    );

    let shutdown = runtime.shutdown();
    assert_eq!(shutdown.orphan_processes, 0);
    assert_eq!(
        shutdown.terminated_modules,
        vec!["respawn-probe".to_string()]
    );
    assert_eq!(
        shutdown.physical_cleanup.phase,
        ModuleCleanupPhase::Settled,
        "{:?}",
        shutdown.physical_cleanup
    );
    assert!(
        !running_or_unreaped(initial_pid),
        "existing child {initial_pid} should still be tracked and terminated on shutdown"
    );
}

#[test]
fn phase_d_boundary_normalize_cleanup_terminate_failure_is_propagated() {
    let mut runtime = start_meta_runtime_with_options(
        single_mutation_module_config("bad-normalize", r#"printf '%s\n' 'not-json'"#),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts");

    let error = runtime
        .spawn_member("bad-normalize", Duration::from_secs(1))
        .expect_err("invalid boundary output should fail");
    let message = match error {
        RuntimeMutationError::Runtime(RuntimeBoundaryError::Process(ProcessBoundaryError::Io(
            message,
        ))) => message,
        other => panic!("unexpected error shape: {other:?}"),
    };
    assert!(message.contains("cleanup terminate failed after normalize error"));

    let warning_present = runtime.merged_events().iter().any(|event| {
        matches!(
            &event.event,
            UnifiedEvent::Module(module_event)
                if module_event.module == "bad-normalize"
                    && module_event.event_type == "supervisor.warning"
        )
    });
    assert!(warning_present);
    runtime.shutdown();
}

#[test]
fn phase_d_boundary_timeout_cleanup_terminate_failure_is_propagated() {
    let mut runtime = start_meta_runtime_with_options(
        single_mutation_module_config("bad-timeout", "sleep 0.08"),
        vec![],
        Duration::from_secs(1),
        RuntimeOptions {
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .expect("runtime starts");

    let error = runtime
        .spawn_member("bad-timeout", Duration::from_millis(5))
        .expect_err("timeout path should fail");
    let message = match error {
        RuntimeMutationError::Runtime(RuntimeBoundaryError::Process(ProcessBoundaryError::Io(
            message,
        ))) => message,
        other => panic!("unexpected error shape: {other:?}"),
    };
    assert!(message.contains("cleanup terminate failed after timeout"));

    // The forced cleanup failure is reported; the dropped process owner still
    // kills and reaps the module (see tests/module_startup_cleanup.rs).
    thread::sleep(Duration::from_millis(120));
    runtime.shutdown();
}

#[test]
fn an_unconfirmed_restart_can_neither_publish_its_old_ready_line_nor_spawn_again() {
    let temp = tempfile::tempdir().unwrap();
    let attempts = temp.path().join("attempts");
    let script = respawn_probe_script(&attempts);
    let mut config = single_mutation_module_config("respawn-probe", &script);
    config.modules[0].restart_policy = RestartPolicy::Always;
    let mut runtime = start_meta_runtime_with_options(
        config,
        vec![],
        Duration::from_secs(2),
        RuntimeOptions {
            always_restart_budget: 2,
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .unwrap();
    let result = runtime.spawn_member("respawn-probe", Duration::from_secs(2));
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&attempts).unwrap().trim(), "1");
    assert!(runtime.loaded_modules().is_empty());
    assert!(
        !runtime
            .merged_events()
            .iter()
            .any(|e| e.event_id == "evt-respawn-1")
    );
    assert_eq!(
        runtime.supervisor_report().transitions.last().unwrap().to,
        ModuleHealthState::Stopped
    );
    assert!(!running_or_unreaped(respawn_probe_pid(&attempts, 1)));
    assert_eq!(runtime.shutdown().orphan_processes, 0);
}

#[test]
fn a_start_with_cleanup_outstanding_cannot_consume_the_retry_budget() {
    let temp = tempfile::tempdir().unwrap();
    let attempts = temp.path().join("attempts");
    let script = format!(
        "echo $$ >> '{}'; printf '%s\n' 'invalid'; exec sleep 30",
        attempts.display()
    );
    let mut config = single_mutation_module_config("pending", &script);
    config.modules[0].restart_policy = RestartPolicy::OnFailure;
    let mut runtime = start_meta_runtime_with_options(
        config,
        vec![],
        Duration::from_secs(2),
        RuntimeOptions {
            on_failure_retry_budget: 2,
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .unwrap();
    assert!(
        runtime
            .spawn_member("pending", Duration::from_secs(2))
            .is_err()
    );
    assert_eq!(
        std::fs::read_to_string(&attempts).unwrap().lines().count(),
        1
    );
    assert_eq!(runtime.module_cleanup_observation().outstanding.len(), 1);
    assert!(runtime.loaded_modules().is_empty());
    let deadline = Instant::now() + Duration::from_secs(5);
    while runtime.progress_module_cleanup().phase != ModuleCleanupPhase::Settled
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(runtime.shutdown().orphan_processes, 0);
}

#[test]
fn a_stopped_host_cannot_admit_another_module_start() {
    let temp = tempfile::tempdir().unwrap();
    let attempts = temp.path().join("attempts");
    let script = respawn_probe_script(&attempts);
    let timeout = Duration::from_secs(5);
    let mut runtime = start_meta_runtime_with_options(
        respawn_probe_config(&script),
        vec![],
        timeout,
        RuntimeOptions::default(),
    )
    .unwrap();
    assert_eq!(runtime.shutdown().orphan_processes, 0);
    assert!(!runtime.is_running());
    let events = runtime.merged_events().len();
    let steps = runtime.supervisor_report().transitions.len();
    let refused = Err(RuntimeMutationError::Stopped);
    assert_eq!(runtime.spawn_member("respawn-probe", timeout), refused);
    for modules in [vec!["respawn-probe".into()], vec![]] {
        assert_eq!(
            runtime.reconcile_modules(modules, timeout),
            Err(RuntimeMutationError::Stopped)
        );
    }
    assert!(runtime.loaded_modules().is_empty());
    assert_eq!(runtime.merged_events().len(), events);
    assert_eq!(runtime.supervisor_report().transitions.len(), steps);
    assert_eq!(std::fs::read_to_string(attempts).unwrap().trim(), "1");
    assert_eq!(
        runtime.module_cleanup_observation().phase,
        ModuleCleanupPhase::Settled
    );
}

#[test]
fn new_starts_cannot_outrun_the_same_modules_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let starts = dir.path().join("starts");
    let script = r#"if [ ! -f '__STARTS__' ]; then
        echo $$ >> '__STARTS__'
        printf '%s\n' 'invalid'
    else
        echo $$ >> '__STARTS__'
        printf '%s\n' '{"event_id":"recovered","source":"module","timestamp_ms":1,"event":{"kind":"module","module":"retry","event_type":"ready","payload":{}}}'
    fi
    exec sleep 30"#.replace("__STARTS__", &starts.display().to_string());
    let mut config = single_mutation_module_config("retry", &script);
    config.modules.push(shell_module(
        "independent",
        r#"printf '%s\n' '{"event_id":"other","source":"module","timestamp_ms":2,"event":{"kind":"module","module":"independent","event_type":"ready","payload":{}}}'; exec sleep 30"#,
        RestartPolicy::Never,
    ));
    let timeout = Duration::from_secs(2);
    let mut runtime = start_meta_runtime_with_options(
        config,
        vec![],
        timeout,
        RuntimeOptions {
            supervisor_test_force_terminate_failure: true,
            ..RuntimeOptions::default()
        },
    )
    .unwrap();
    assert!(runtime.spawn_member("retry", timeout).is_err());
    let pending = runtime.module_cleanup_observation().outstanding;
    assert_eq!(pending.len(), 1);
    let child = pending[0].process_id;
    let history = runtime.supervisor_report().clone();
    let refused = |error| {
        assert!(matches!(
            error,
            RuntimeMutationError::Runtime(RuntimeBoundaryError::Process(
                ProcessBoundaryError::CleanupUnconfirmed { pid, .. }
            )) if pid == child
        ));
    };
    refused(runtime.spawn_member("retry", timeout).unwrap_err());
    refused(
        runtime
            .reconcile_modules(vec!["retry".into()], timeout)
            .unwrap_err(),
    );
    assert_eq!(runtime.module_cleanup_observation().outstanding, pending);
    assert_eq!(*runtime.supervisor_report(), history);
    assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 1);
    assert!(runtime.loaded_modules().is_empty());

    runtime.spawn_member("independent", timeout).unwrap();
    assert_eq!(runtime.loaded_modules(), vec!["independent"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let cleanup = runtime.progress_module_cleanup();
        if cleanup.phase == ModuleCleanupPhase::Settled {
            assert_eq!(cleanup.reaped.len(), 1);
            assert_eq!(cleanup.reaped[0].process_id, child);
            break;
        }
        assert!(Instant::now() < deadline, "retained child did not exit");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        runtime
            .reconcile_modules(vec!["retry".into()], timeout)
            .unwrap(),
        1
    );
    assert_eq!(std::fs::read_to_string(&starts).unwrap().lines().count(), 2);
    assert_eq!(runtime.loaded_modules(), vec!["independent", "retry"]);
    assert_eq!(runtime.shutdown().orphan_processes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_rpc_retries_reap_only_the_requested_module_before_relaunch() {
    use meerkat_meta::{UnifiedRuntime, handle_unified_rpc_json};
    use serde_json::{Value, json};
    use std::sync::Arc;

    async fn cleanup(host: &UnifiedRuntime) -> meerkat_meta::ModuleCleanupObservation {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(observation) = host.try_module_cleanup_observation() {
                    return observation;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("module runtime remained busy")
    }

    let dir = tempfile::tempdir().unwrap();
    let module = |id: &str| {
        // A zombie still answers kill -0. Check from the replacement itself
        // so a reap after publication cannot make a premature launch pass.
        let script = r#"starts='__STARTS__'
            if [ ! -f "$starts" ]; then
                echo $$ > "$starts"
                printf '%s\n' 'invalid'
            else
                read -r previous < "$starts"
                echo $$ >> "$starts"
                if kill -0 "$previous" 2>/dev/null; then exit 1; fi
                printf '%s\n' '{"event_id":"ready-__ID__","source":"module","timestamp_ms":1,"event":{"kind":"module","module":"__ID__","event_type":"ready","payload":{}}}'
            fi
            exec sleep 30"#
            .replace("__STARTS__", &dir.path().join(id).display().to_string())
            .replace("__ID__", id);
        shell_module(id, &script, RestartPolicy::Never)
    };
    let config = MetaConfig {
        modules: vec![module("first"), module("second")],
        discovery: DiscoverySpec {
            namespace: "rpc-retry".into(),
            modules: vec![],
        },
        pre_spawn: vec![],
    };
    let definition = meerkat_mob::MobDefinition::from_toml(
        r#"[mob]
id = "module-retry"
[profiles.default]
model = "gpt-5.5"
external_addressable = true
"#,
    )
    .unwrap();
    let timeout = Duration::from_secs(2);
    let host = Box::pin(
        UnifiedRuntime::builder()
            .definition(definition)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .module_config(config)
            .runtime_options(RuntimeOptions {
                supervisor_test_force_terminate_failure: true,
                ..RuntimeOptions::default()
            })
            .timeout(timeout)
            .build(),
    )
    .await
    .unwrap();

    for id in ["first", "second"] {
        assert!(host.spawn_member(id, timeout).await.is_err());
    }
    let retained = cleanup(&host).await.outstanding;
    assert_eq!(retained.len(), 2);
    assert!(retained.iter().all(|child| !child.kill_sent));

    for (id, method, params) in [
        ("first", "meta/spawn_member", json!({"module_id": "first"})),
        ("second", "meta/reconcile", json!({"modules": ["second"]})),
    ] {
        let request =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let raw = handle_unified_rpc_json(&host, &request, timeout, None, None).await;
            let reply: Value = serde_json::from_str(&raw).unwrap();
            if reply["result"]["accepted"] == true {
                break;
            }
            assert!(raw.contains("CleanupUnconfirmed"), "{raw}");
            assert!(Instant::now() < deadline, "cleanup did not advance: {raw}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let starts = std::fs::read_to_string(dir.path().join(id)).unwrap();
        assert_eq!(starts.lines().count(), 2);
        assert!(host.loaded_modules().await.contains(&id.to_string()));
        if id == "first" {
            let pending = cleanup(&host).await.outstanding;
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].module_id, "second");
            assert!(!pending[0].kill_sent);
        }
    }
    assert_eq!(cleanup(&host).await.phase, ModuleCleanupPhase::Settled);
    assert_eq!(host.shutdown().await.module_shutdown.orphan_processes, 0);
}
