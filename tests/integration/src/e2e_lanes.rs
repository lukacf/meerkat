use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use futures::stream::{FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, Semaphore};
use tokio::time::{Duration, timeout};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub enum Lane {
    Build,
    System,
    Live,
    Smoke,
    /// Auth-lane: local mock OAuth browser plumbing, token lifecycle,
    /// refresh/restart/logout coverage, plus optional live canaries when
    /// seeded credentials are configured.
    Auth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionMode {
    Cargo,
    Prebuilt,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum E2eSelection {
    Lane(Lane),
    Scenario(u16),
    Suite(String),
    SmokeTest(String),
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArtifactRequirement {
    RustBin(RustBinRequirement),
    RustTest(RustTestRequirement),
    NodeBuild { cwd: String, setup: NodeSetup },
    PythonEnv { cwd: String },
}

/// How much of a node workspace a selected spec needs materialized, derived
/// from the setup commands the spec itself declares. Ordered so the merge of
/// two specs sharing a workspace is the larger of the two.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeSetup {
    /// The workspace's own packages (and, for the browser workspace, the
    /// Playwright browser).
    Packages,
    /// Additionally the web SDK packages and its WASM runtime bundle.
    WebRuntime,
}

impl NodeSetup {
    fn for_spec(spec: &Spec) -> Self {
        if spec.pre_commands.iter().any(|command| {
            *command == WEB_RUNTIME_BUILD_IF_STALE || command.join(" ").contains("sdks/web")
        }) {
            Self::WebRuntime
        } else {
            Self::Packages
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
pub struct RustBinRequirement {
    pub package: String,
    pub bin: String,
    pub features: BTreeSet<String>,
    pub all_features: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize)]
pub struct RustTestRequirement {
    pub package: String,
    pub test_target: String,
    pub features: BTreeSet<String>,
    pub all_features: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PlannedSpec {
    pub label: String,
    pub lane: Lane,
    pub id: Option<u16>,
    pub suite: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct E2ePlan {
    pub specs: Vec<PlannedSpec>,
    pub requirements: Vec<ArtifactRequirement>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub struct ArtifactManifest {
    #[serde(default)]
    pub rust_bins: BTreeMap<String, PathBuf>,
    #[serde(default)]
    pub rust_tests: BTreeMap<String, PathBuf>,
}

#[derive(Clone, Copy)]
enum OutputPolicy {
    CargoTest,
    Pytest,
    NodeTest,
    ExitOnly,
}

#[derive(Clone, Copy)]
enum CommandSpec {
    CargoTest {
        package: &'static str,
        test_target: &'static str,
        test_name: &'static str,
        features: &'static [&'static str],
        all_features: bool,
    },
    Pytest {
        test_file: &'static str,
        test_name: &'static str,
    },
    NodeTest {
        test_file: &'static str,
        test_name: &'static str,
    },
    Raw {
        argv: &'static [&'static str],
        output_policy: OutputPolicy,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CommandLockMode {
    ScenarioLocal,
    Shared,
}

struct CommandEntry {
    spec: &'static Spec,
    command: Vec<String>,
}

struct BuiltCommands {
    pre_commands: Vec<Vec<String>>,
    command: Vec<String>,
    output_policy: OutputPolicy,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Spec {
    id: Option<u16>,
    lane: Lane,
    title: &'static str,
    timeout_secs: u64,
    required_env: &'static [&'static [&'static str]],
    required_bins: &'static [&'static str],
    cwd: &'static str,
    env: &'static [(&'static str, &'static str)],
    cargo_bin_env: &'static [&'static str],
    pre_commands: &'static [&'static [&'static str]],
    command: CommandSpec,
}

struct CompletedCommand {
    output: String,
}

const WEB_RUNTIME_BUILD_IF_STALE: &[&str] = &[
    "/bin/sh",
    "-c",
    "wasm_dir=\"${MEERKAT_WEB_WASM_OUT_DIR:-../../../sdks/web/wasm}\"; if test \"${MEERKAT_E2E_ASSUME_WEB_WASM_PREBUILT:-0}\" = 1; then test -f \"${wasm_dir}/meerkat_web_runtime.js\" && test -f \"${wasm_dir}/meerkat_web_runtime_bg.wasm\" || { echo \"missing assumed prebuilt web WASM bundle in ${wasm_dir}\" >&2; exit 1; }; elif test ! -f \"${wasm_dir}/meerkat_web_runtime.js\" || test ! -f \"${wasm_dir}/meerkat_web_runtime_bg.wasm\" || test -n \"$(find ../../../meerkat-web-runtime ../../../sdks/web/src ../../../sdks/web/scripts ../../../sdks/web/package.json ../../../sdks/web/tsconfig.json -type f -newer \"${wasm_dir}/meerkat_web_runtime_bg.wasm\" -print -quit)\"; then npm --prefix ../../../sdks/web run build; fi",
];

const MEERKAT_E2E_EXECUTION_MODE: &str = "MEERKAT_E2E_EXECUTION_MODE";
const MEERKAT_E2E_ARTIFACT_MANIFEST: &str = "MEERKAT_E2E_ARTIFACT_MANIFEST";

#[macro_export]
macro_rules! e2e_smoke_lane_entries {
    ($receiver:ident) => {
        $receiver! {
            scenario(e2e_smoke_s16_rpc_kitchen_sink, 16);
            scenario(e2e_smoke_s21_rpc_mob_callback_tools, 21);
            scenario(e2e_smoke_s22_rpc_transport_backpressure, 22);
            scenario(e2e_smoke_s23_rest_sse_follow_up, 23);
            scenario(e2e_smoke_s25_rest_reload_and_resume, 25);
            scenario(e2e_smoke_s26_cli_run_and_resume, 26);
            scenario(e2e_smoke_s27_cli_shell_and_structured_output, 27);
            scenario(e2e_smoke_s28_cli_signed_mobpack_deploy, 28);
            scenario(e2e_smoke_s30_cli_mob_flow_probe, 30);
            scenario(e2e_smoke_s31_mcp_stdio_run_and_resume, 31);
            scenario(e2e_smoke_s38_python_sdk_context_injection, 38);
            scenario(e2e_smoke_s39_python_sdk_persistent_reconnect, 39);
            scenario(e2e_smoke_s40_python_sdk_mixed_provider_swarm_probe, 40);
            scenario(e2e_smoke_s43_typescript_sdk_persistent_reconnect, 43);
            scenario(e2e_smoke_s44_typescript_sdk_mixed_provider_swarm_probe, 44);
            scenario(e2e_smoke_s47_browser_mobpack_session_flow, 47);
            scenario(e2e_smoke_s48_browser_raw_mob_lifecycle, 48);
            scenario(e2e_smoke_s49_rpc_rest_shared_realm_roundtrip, 49);
            scenario(e2e_smoke_s50_rest_cli_shared_realm_roundtrip, 50);
            scenario(e2e_smoke_s51_rpc_mcp_shared_realm_parity, 51);
            scenario(e2e_smoke_s52_cli_rpc_cli_continuity, 52);
            scenario(e2e_smoke_s53_cli_rest_cli_continuity, 53);
            scenario(e2e_smoke_s54_shared_realm_mob_visibility, 54);
            scenario(e2e_smoke_s55_rpc_rest_callback_peer_storm_resume, 55);
            scenario(e2e_smoke_s71_live_adapter_channel_lifecycle_rpc_ws, 71);
            scenario(e2e_smoke_s72_live_adapter_model_switch_continuity, 72);
            scenario(e2e_smoke_s73_cli_generate_image_openai_default, 73);
            scenario(e2e_smoke_s74_python_sdk_gemini_image_provider_params, 74);
            scenario(e2e_smoke_s75_typescript_sdk_openai_image_provider_params, 75);
            scenario(e2e_smoke_s76_typescript_sdk_cross_provider_image_model_switch_stress, 76);
            scenario(e2e_smoke_s77_typescript_sdk_stacked_image_turn, 77);
            scenario(e2e_smoke_s78_typescript_sdk_cross_provider_image_relay, 78);
            scenario(e2e_smoke_s79_typescript_sdk_mob_image_critic, 79);
            scenario(e2e_smoke_s80_typescript_sdk_persisted_generated_image_resume, 80);
            scenario(e2e_smoke_s81_typescript_sdk_parallel_image_storm, 81);
            scenario(e2e_smoke_s82_typescript_sdk_blob_image_roundtrip, 82);
            scenario(e2e_smoke_s83_comms_multimodal_mcp_roundtrip, 83);
            scenario(e2e_smoke_s84_mob_generated_image_comms_roundtrip, 84);
            scenario(e2e_smoke_s85_workgraph_downstream_agent_spine, 85);
            scenario(e2e_smoke_s86_mob_provider_image_relay_readout, 86);
            scenario(e2e_smoke_s87_rpc_transcript_rewrite_revision_graph, 87);
            scenario(e2e_smoke_s88_adaptive_mobpack_finish_decision_live, 88);
            scenario(e2e_smoke_s89_cli_mobpack_callable_flow_run_live, 89);
            scenario(e2e_smoke_s90_openai_responses_tool_result_image_output, 90);
            scenario(e2e_smoke_s91_live_adapter_image_input, 91);
            scenario(e2e_smoke_s92_remote_mob_live_placed_overlay_roundtrip, 92);
            scenario(e2e_smoke_s93_remote_mob_two_host_constellation_join, 93);
            scenario(e2e_smoke_s94_cli_shorthand_prompt, 94);
            scenario(e2e_smoke_s95_cli_slow_mcp_resume_journey, 95);
            scenario(e2e_smoke_s96_mob_fork_off_vertical, 96);
            scenario(e2e_smoke_s97_gpt_live_public_client_context_vertical, 97);
            scenario(e2e_smoke_s98_gpt_live_public_playback_settlement_and_reopen, 98);
            scenario(e2e_smoke_s99_gpt_live_public_concurrent_context, 99);
            scenario(e2e_smoke_s100_gpt_live_public_morning_standup, 100);
            scenario(e2e_smoke_s101_gpt_live_public_busy_backend, 101);
            scenario(e2e_smoke_s102_gpt_live_public_who_are_you, 102);
            scenario(e2e_smoke_s103_gpt_live_public_interrupt_and_recover, 103);
            scenario(e2e_smoke_s104_gpt_live_public_handoff_voice_typed_voice, 104);
            scenario(e2e_smoke_s105_gpt_live_public_fork_and_merge_parallel, 105);
            scenario(e2e_smoke_s106_gpt_live_public_long_haul, 106);
            scenario(e2e_smoke_s107_gpt_live_public_stuck_close_convergence, 107);
            suite(e2e_smoke_rpc_dynamic_tool_pickup, "rpc-dynamic-tool-pickup");
            suite(e2e_smoke_rpc_deferred_catalog_session, "rpc-deferred-catalog-session");
            suite(e2e_smoke_cli_background_job_active_turn, "cli-background-job-active-turn");
            suite(e2e_smoke_cli_background_job_idle_keepalive, "cli-background-job-idle-keepalive");
            suite(e2e_smoke_durable_jobs_workgraph_feed, "durable-jobs-workgraph-feed");
            suite(e2e_smoke_durable_jobs_workgraph_recovery, "durable-jobs-workgraph-recovery");
            suite(e2e_smoke_work_order_evidence_and_register, "work-order-evidence-and-register");
            suite(e2e_smoke_instruction_edit_fresh_run, "instruction-edit-fresh-run");
            suite(e2e_smoke_mob_live_smoke, "mob-live-smoke");
            suite(e2e_smoke_mob_external_tcp_production_drain, "mob-external-tcp-production-drain");
            suite(e2e_smoke_rust_sdk_persist_resume, "rust-sdk-persist-resume");
            suite(e2e_smoke_rust_sdk_hooks, "rust-sdk-hooks");
            suite(e2e_smoke_cli_storage_split_brain, "cli-storage-split-brain");
            suite(e2e_smoke_mob_flow_runtime_suite, "mob-flow-runtime");
            suite(e2e_smoke_turbo_s_idle_burn, "mob-idle-burn");
            suite(e2e_smoke_turbo_s_turn_latency, "mob-turn-latency");
            suite(e2e_smoke_model_fallback_boundaries, "model-fallback-boundaries");
            suite(e2e_smoke_model_fallback_context, "model-fallback-context");
            suite(e2e_smoke_adr_infrastructure_policy_control, "adr-infrastructure-policy-control");
        }
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmokeEntry {
    Scenario {
        test_name: &'static str,
        id: u16,
    },
    Suite {
        test_name: &'static str,
        suite: &'static str,
    },
}

macro_rules! smoke_entry {
    (scenario, $test_name:ident, $id:literal) => {
        SmokeEntry::Scenario {
            test_name: stringify!($test_name),
            id: $id,
        }
    };
    (suite, $test_name:ident, $suite:literal) => {
        SmokeEntry::Suite {
            test_name: stringify!($test_name),
            suite: $suite,
        }
    };
}

macro_rules! smoke_entries {
    ($($kind:ident($test_name:ident, $value:tt);)*) => {
        &[
            $(smoke_entry!($kind, $test_name, $value),)*
        ]
    };
}

const SMOKE_ENTRIES: &[SmokeEntry] = crate::e2e_smoke_lane_entries!(smoke_entries);

#[derive(Clone, Debug)]
enum PreCommandState {
    Running,
    Done,
    Failed(String),
}

impl ExecutionMode {
    fn from_env() -> Result<Self, String> {
        match std::env::var(MEERKAT_E2E_EXECUTION_MODE) {
            Ok(value)
                if matches!(
                    value.as_str(),
                    "prebuilt" | "PREBUILT" | "Prebuilt" | "1" | "true" | "TRUE"
                ) =>
            {
                Ok(Self::Prebuilt)
            }
            Ok(value)
                if matches!(
                    value.as_str(),
                    "cargo" | "CARGO" | "Cargo" | "0" | "false" | "FALSE"
                ) =>
            {
                Ok(Self::Cargo)
            }
            Ok(value) => Err(format!(
                "unknown {MEERKAT_E2E_EXECUTION_MODE} value '{value}' (expected cargo or prebuilt)"
            )),
            Err(_) => Ok(Self::Cargo),
        }
    }
}

impl ArtifactManifest {
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        serde_json::from_str(json)
            .map_err(|error| format!("invalid e2e artifact manifest: {error}"))
    }

    pub fn from_path(path: &Path) -> Result<Self, String> {
        let content = std::fs::read_to_string(path).map_err(|error| {
            format!(
                "failed to read e2e artifact manifest {}: {error}",
                path.display()
            )
        })?;
        Self::from_json_str(&content)
    }

    fn from_env() -> Result<Self, String> {
        let path = std::env::var(MEERKAT_E2E_ARTIFACT_MANIFEST).map_err(|_| {
            format!(
                "{MEERKAT_E2E_EXECUTION_MODE}=prebuilt requires {MEERKAT_E2E_ARTIFACT_MANIFEST}"
            )
        })?;
        Self::from_path(Path::new(&path))
    }

    fn rust_bin(&self, bin: &str) -> Result<&Path, String> {
        self.rust_bins
            .get(bin)
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                format!(
                    "e2e artifact manifest is missing rust_bins.{bin}; materialize the selected lane before running prebuilt mode"
                )
            })
    }

    fn rust_test(&self, package: &str, test_target: &str) -> Result<&Path, String> {
        let key = rust_test_manifest_key(package, test_target);
        self.rust_tests
            .get(&key)
            .map(PathBuf::as_path)
            .ok_or_else(|| {
                format!(
                    "e2e artifact manifest is missing rust_tests.{key}; materialize the selected lane before running prebuilt mode"
                )
            })
    }
}

pub fn plan_for_selection(selection: &E2eSelection) -> Result<E2ePlan, String> {
    let selected = select_specs(selection)?;
    Ok(plan_for_specs(&selected))
}

pub fn smoke_test_filter_for_selection(selection: &E2eSelection) -> Result<Option<String>, String> {
    match selection {
        E2eSelection::Lane(Lane::Smoke) => Ok(None),
        E2eSelection::Scenario(id) => {
            require_smoke_scenario_entry(*id)?;
            Ok(Some(format!("e2e_smoke_s{id}_")))
        }
        E2eSelection::Suite(name) => smoke_entry_for_suite(name)
            .map(SmokeEntry::test_name)
            .map(str::to_string)
            .map(Some)
            .ok_or_else(|| format!("unknown e2e-smoke suite '{name}'")),
        E2eSelection::SmokeTest(name) => {
            require_smoke_test_name(name)?;
            Ok(Some(name.clone()))
        }
        E2eSelection::Lane(lane) => Err(format!(
            "smoke test filters are only defined for the e2e-smoke lane, got {lane:?}"
        )),
    }
}

pub async fn run_catalog_scenario(id: u16) -> Result<(), String> {
    let Some(spec) = scenario_spec(id) else {
        return Err(format!("unknown catalog scenario id {id}"));
    };
    run_spec(spec).await
}

pub async fn run_named_suite(name: &str) -> Result<(), String> {
    let Some(spec) = suite_spec(name) else {
        return Err(format!("unknown lane suite '{name}'"));
    };
    run_spec(spec).await
}

pub async fn run_prebuilt_smoke_selection(
    selection: &E2eSelection,
    manifest_path: &Path,
) -> Result<(), String> {
    let mut selected = select_specs(selection)?;
    order_smoke_specs_for_runtime(&mut selected);
    let manifest = Arc::new(ArtifactManifest::from_path(manifest_path)?);
    let scheduler = Arc::new(SmokeScheduler::from_env(selected.len()));
    eprintln!(
        "e2e smoke scheduler: specs={}, jobs={}, media_jobs={}, mob_suite_jobs={}",
        selected.len(),
        scheduler.jobs,
        scheduler.media_jobs,
        scheduler.mob_suite_jobs
    );

    let mut pending = FuturesUnordered::new();
    for selected_spec in selected {
        if selected_spec.spec.lane != Lane::Smoke {
            return Err(format!(
                "{} belongs to {:?}, not the e2e-smoke lane",
                run_label(selected_spec.spec),
                selected_spec.spec.lane
            ));
        }
        let manifest = Arc::clone(&manifest);
        let scheduler = Arc::clone(&scheduler);
        pending.push(run_prebuilt_smoke_spec(
            selected_spec.spec,
            scheduler,
            manifest,
        ));
    }

    let mut failures = Vec::new();
    while let Some(result) = pending.next().await {
        match result {
            Ok(()) => {}
            Err(error) => failures.push(error),
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} e2e-smoke spec(s) failed:\n{}",
            failures.len(),
            failures
                .into_iter()
                .map(|failure| format!("- {failure}"))
                .collect::<Vec<_>>()
                .join("\n")
        ))
    }
}

async fn run_prebuilt_smoke_spec(
    spec: &'static Spec,
    scheduler: Arc<SmokeScheduler>,
    manifest: Arc<ArtifactManifest>,
) -> Result<(), String> {
    let _permits = scheduler.acquire(spec).await?;
    run_spec_with_mode(spec, ExecutionMode::Prebuilt, Some(manifest.as_ref())).await
}

struct SmokeScheduler {
    jobs: usize,
    media_jobs: usize,
    mob_suite_jobs: usize,
    global: Arc<Semaphore>,
    media: Arc<Semaphore>,
    mob_suite: Arc<Semaphore>,
}

impl SmokeScheduler {
    fn from_env(selected_count: usize) -> Self {
        let jobs = smoke_scheduler_limit("MEERKAT_E2E_SMOKE_JOBS", 12, selected_count);
        let media_jobs = smoke_scheduler_limit("MEERKAT_E2E_SMOKE_MEDIA_JOBS", 6, selected_count);
        let mob_suite_jobs =
            smoke_scheduler_limit("MEERKAT_E2E_SMOKE_MOB_SUITE_JOBS", 2, selected_count);
        Self {
            jobs,
            media_jobs,
            mob_suite_jobs,
            global: Arc::new(Semaphore::new(jobs)),
            media: Arc::new(Semaphore::new(media_jobs)),
            mob_suite: Arc::new(Semaphore::new(mob_suite_jobs)),
        }
    }

    async fn acquire(&self, spec: &'static Spec) -> Result<SmokePermits, String> {
        let class = smoke_runtime_class(spec);
        let class_permit =
            match class {
                SmokeRuntimeClass::Media => {
                    Some(
                        self.media.clone().acquire_owned().await.map_err(|_| {
                            format!("media scheduler closed for {}", run_label(spec))
                        })?,
                    )
                }
                SmokeRuntimeClass::MobSuite => {
                    Some(self.mob_suite.clone().acquire_owned().await.map_err(|_| {
                        format!("mob-suite scheduler closed for {}", run_label(spec))
                    })?)
                }
                SmokeRuntimeClass::Browser | SmokeRuntimeClass::Standard => None,
            };
        let global_permits = if matches!(class, SmokeRuntimeClass::Browser) {
            self.jobs
        } else {
            1
        };
        let global = self
            .global
            .clone()
            .acquire_many_owned(u32::try_from(global_permits).unwrap_or(u32::MAX))
            .await
            .map_err(|_| {
                format!(
                    "e2e smoke scheduler closed before starting {}",
                    run_label(spec)
                )
            })?;
        eprintln!(
            "e2e smoke scheduler dispatch: {} [{class:?}]",
            run_label(spec)
        );
        Ok(SmokePermits {
            _global: global,
            _class: class_permit,
        })
    }
}

struct SmokePermits {
    _global: tokio::sync::OwnedSemaphorePermit,
    _class: Option<tokio::sync::OwnedSemaphorePermit>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmokeRuntimeClass {
    Standard,
    Media,
    MobSuite,
    Browser,
}

fn smoke_runtime_class(spec: &Spec) -> SmokeRuntimeClass {
    let label = run_label(spec).to_ascii_lowercase();
    if label.contains("browser ") {
        return SmokeRuntimeClass::Browser;
    }
    if label.contains("mob flow runtime") || label.contains("partial resume collaborative joke") {
        return SmokeRuntimeClass::MobSuite;
    }
    if label.contains("image") || label.contains("audio") {
        return SmokeRuntimeClass::Media;
    }
    SmokeRuntimeClass::Standard
}

fn smoke_scheduler_limit(name: &str, default: usize, selected_count: usize) -> usize {
    let parsed = std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default);
    parsed.min(selected_count.max(1))
}

fn order_smoke_specs_for_runtime(selected: &mut [SelectedSpec]) {
    selected.sort_by_key(|selected_spec| Reverse(smoke_runtime_priority(selected_spec.spec)));
}

fn smoke_runtime_priority(spec: &Spec) -> u16 {
    match spec.id {
        Some(73) => return 880,
        Some(74) => return 870,
        Some(76) => return 860,
        Some(77) => return 850,
        Some(75) => return 840,
        Some(79) => return 830,
        Some(80) => return 820,
        Some(82) => return 810,
        Some(81) => return 800,
        Some(78) => return 790,
        Some(54) => return 700,
        Some(55) => return 690,
        Some(49) | Some(51) => return 680,
        _ => {}
    }

    let label = run_label(spec).to_ascii_lowercase();
    if label.contains("mob flow runtime") {
        return 760;
    }
    if label.contains("partial resume collaborative joke") {
        return 750;
    }
    match smoke_runtime_class(spec) {
        SmokeRuntimeClass::Media => 500,
        SmokeRuntimeClass::MobSuite => 400,
        SmokeRuntimeClass::Standard => 100,
        SmokeRuntimeClass::Browser => 50,
    }
}

fn select_specs(selection: &E2eSelection) -> Result<Vec<SelectedSpec>, String> {
    match selection {
        E2eSelection::Lane(Lane::Smoke) => SMOKE_ENTRIES
            .iter()
            .copied()
            .map(selected_spec_for_smoke_entry)
            .collect(),
        E2eSelection::Lane(lane) => Err(format!("planning is not implemented for {lane:?} lane")),
        E2eSelection::Scenario(id) => {
            let spec =
                scenario_spec(*id).ok_or_else(|| format!("unknown catalog scenario id {id}"))?;
            Ok(vec![SelectedSpec { spec, suite: None }])
        }
        E2eSelection::Suite(name) => {
            let spec = suite_spec(name).ok_or_else(|| format!("unknown lane suite '{name}'"))?;
            Ok(vec![SelectedSpec {
                spec,
                suite: Some(name.clone()),
            }])
        }
        E2eSelection::SmokeTest(name) => {
            let (spec, suite) = spec_for_smoke_test_name(name)?;
            Ok(vec![SelectedSpec { spec, suite }])
        }
    }
}

#[derive(Clone)]
struct SelectedSpec {
    spec: &'static Spec,
    suite: Option<String>,
}

impl SmokeEntry {
    fn test_name(self) -> &'static str {
        match self {
            Self::Scenario { test_name, .. } | Self::Suite { test_name, .. } => test_name,
        }
    }
}

fn smoke_entry_for_scenario_id(id: u16) -> Option<SmokeEntry> {
    SMOKE_ENTRIES
        .iter()
        .copied()
        .find(|entry| matches!(*entry, SmokeEntry::Scenario { id: entry_id, .. } if entry_id == id))
}

fn smoke_entry_for_suite(name: &str) -> Option<SmokeEntry> {
    SMOKE_ENTRIES
        .iter()
        .copied()
        .find(|entry| matches!(*entry, SmokeEntry::Suite { suite, .. } if suite == name))
}

fn smoke_entry_for_test_name(name: &str) -> Option<SmokeEntry> {
    SMOKE_ENTRIES
        .iter()
        .copied()
        .find(|entry| entry.test_name() == name)
}

fn require_smoke_scenario_entry(id: u16) -> Result<SmokeEntry, String> {
    if let Some(entry) = smoke_entry_for_scenario_id(id) {
        return Ok(entry);
    }

    let Some(spec) = scenario_spec(id) else {
        return Err(format!("unknown catalog scenario id {id}"));
    };
    Err(format!(
        "scenario {id} belongs to {:?}, not the e2e-smoke lane",
        spec.lane
    ))
}

fn require_smoke_test_name(name: &str) -> Result<SmokeEntry, String> {
    smoke_entry_for_test_name(name).ok_or_else(|| format!("unknown e2e-smoke test '{name}'"))
}

fn selected_spec_for_smoke_entry(entry: SmokeEntry) -> Result<SelectedSpec, String> {
    match entry {
        SmokeEntry::Scenario { id, .. } => {
            let spec =
                scenario_spec(id).ok_or_else(|| format!("unknown e2e-smoke scenario id {id}"))?;
            if spec.lane != Lane::Smoke {
                return Err(format!(
                    "scenario {id} belongs to {:?}, not the e2e-smoke lane",
                    spec.lane
                ));
            }
            Ok(SelectedSpec { spec, suite: None })
        }
        SmokeEntry::Suite { suite, .. } => {
            let spec =
                suite_spec(suite).ok_or_else(|| format!("unknown e2e-smoke suite '{suite}'"))?;
            Ok(SelectedSpec {
                spec,
                suite: Some(suite.to_string()),
            })
        }
    }
}

fn plan_for_specs(selected: &[SelectedSpec]) -> E2ePlan {
    let mut rust_bins = BTreeMap::<String, RustBinRequirement>::new();
    let mut rust_tests = BTreeMap::<String, RustTestRequirement>::new();
    let mut node_builds = BTreeMap::<String, NodeSetup>::new();
    let mut python_envs = BTreeSet::<String>::new();

    for selected_spec in selected {
        collect_spec_requirements(
            selected_spec.spec,
            &mut rust_bins,
            &mut rust_tests,
            &mut node_builds,
            &mut python_envs,
        );
    }

    let mut requirements = Vec::new();
    requirements.extend(rust_bins.into_values().map(ArtifactRequirement::RustBin));
    requirements.extend(rust_tests.into_values().map(ArtifactRequirement::RustTest));
    requirements.extend(
        node_builds
            .into_iter()
            .map(|(cwd, setup)| ArtifactRequirement::NodeBuild { cwd, setup }),
    );
    requirements.extend(
        python_envs
            .into_iter()
            .map(|cwd| ArtifactRequirement::PythonEnv { cwd }),
    );
    requirements.sort();

    E2ePlan {
        specs: selected
            .iter()
            .map(|selected_spec| PlannedSpec {
                label: run_label(selected_spec.spec),
                lane: selected_spec.spec.lane,
                id: selected_spec.spec.id,
                suite: selected_spec.suite.clone(),
            })
            .collect(),
        requirements,
    }
}

fn spec_for_smoke_test_name(name: &str) -> Result<(&'static Spec, Option<String>), String> {
    let selected = selected_spec_for_smoke_entry(require_smoke_test_name(name)?)?;
    Ok((selected.spec, selected.suite))
}

fn collect_spec_requirements(
    spec: &Spec,
    rust_bins: &mut BTreeMap<String, RustBinRequirement>,
    rust_tests: &mut BTreeMap<String, RustTestRequirement>,
    node_builds: &mut BTreeMap<String, NodeSetup>,
    python_envs: &mut BTreeSet<String>,
) {
    let require_node_build = |node_builds: &mut BTreeMap<String, NodeSetup>| {
        let setup = NodeSetup::for_spec(spec);
        node_builds
            .entry(spec.cwd.to_string())
            .and_modify(|merged| *merged = (*merged).max(setup))
            .or_insert(setup);
    };
    match spec.command {
        CommandSpec::CargoTest {
            package,
            test_target,
            features,
            all_features,
            ..
        } => {
            merge_rust_test(
                rust_tests,
                RustTestRequirement::new(package, test_target, features, all_features),
            );
            if let Some(bin) = default_bin_for_package(package) {
                merge_rust_bin(
                    rust_bins,
                    RustBinRequirement::new(package, bin, features, all_features),
                );
            }
        }
        CommandSpec::Pytest { .. } => {
            python_envs.insert(spec.cwd.to_string());
        }
        CommandSpec::NodeTest { .. } => {
            require_node_build(node_builds);
        }
        CommandSpec::Raw { argv, .. } => {
            if let Some(requirement) = parse_cargo_test_requirement(argv) {
                if let Some(bin) = default_bin_for_package(&requirement.package) {
                    merge_rust_bin(
                        rust_bins,
                        RustBinRequirement {
                            package: requirement.package.clone(),
                            bin: bin.to_string(),
                            features: requirement.features.clone(),
                            all_features: requirement.all_features,
                        },
                    );
                }
                merge_rust_test(rust_tests, requirement);
            }
            if command_mentions_node_setup(argv) {
                require_node_build(node_builds);
            }
            if command_mentions_python_setup(argv) {
                python_envs.insert(spec.cwd.to_string());
            }
        }
    }

    for command in spec.pre_commands {
        if let Some(requirement) = parse_cargo_build_requirement(command) {
            merge_rust_bin(rust_bins, requirement);
        }
        if command_mentions_node_setup(command) {
            require_node_build(node_builds);
        }
        if command_mentions_python_setup(command) {
            python_envs.insert(spec.cwd.to_string());
        }
    }

    for binary in spec.cargo_bin_env {
        if let Some(package) = package_for_bin(binary) {
            merge_rust_bin(
                rust_bins,
                RustBinRequirement::new(package, *binary, &[], false),
            );
        }
    }

    for (key, value) in spec.env {
        if key.starts_with("RKAT_TEST_BIN_") {
            if let Some(binary) = bin_from_rkat_test_bin_env(key)
                && let Some(package) = package_for_bin(&binary)
            {
                merge_rust_bin(
                    rust_bins,
                    RustBinRequirement::new(package, &binary, &[], false),
                );
            }
        } else if *key == "MEERKAT_BIN_PATH"
            && let Some(binary) = binary_from_artifact_path_template(value)
            && let Some(package) = package_for_bin(&binary)
        {
            merge_rust_bin(
                rust_bins,
                RustBinRequirement::new(package, &binary, &[], false),
            );
        }
    }
}

impl RustBinRequirement {
    fn new(
        package: impl Into<String>,
        bin: impl Into<String>,
        features: &[&str],
        all_features: bool,
    ) -> Self {
        Self {
            package: package.into(),
            bin: bin.into(),
            features: features
                .iter()
                .map(|feature| (*feature).to_string())
                .collect(),
            all_features,
        }
    }

    fn key(&self) -> String {
        format!("{}:{}", self.package, self.bin)
    }
}

impl RustTestRequirement {
    fn new(
        package: impl Into<String>,
        test_target: impl Into<String>,
        features: &[&str],
        all_features: bool,
    ) -> Self {
        Self {
            package: package.into(),
            test_target: test_target.into(),
            features: features
                .iter()
                .map(|feature| (*feature).to_string())
                .collect(),
            all_features,
        }
    }

    fn key(&self) -> String {
        rust_test_manifest_key(&self.package, &self.test_target)
    }
}

fn merge_rust_bin(
    requirements: &mut BTreeMap<String, RustBinRequirement>,
    requirement: RustBinRequirement,
) {
    let key = requirement.key();
    requirements
        .entry(key)
        .and_modify(|existing| {
            existing.features.extend(requirement.features.clone());
            existing.all_features |= requirement.all_features;
        })
        .or_insert(requirement);
}

fn merge_rust_test(
    requirements: &mut BTreeMap<String, RustTestRequirement>,
    requirement: RustTestRequirement,
) {
    let key = requirement.key();
    requirements
        .entry(key)
        .and_modify(|existing| {
            existing.features.extend(requirement.features.clone());
            existing.all_features |= requirement.all_features;
        })
        .or_insert(requirement);
}

fn parse_cargo_build_requirement(command: &[&str]) -> Option<RustBinRequirement> {
    if !is_cargo_command(command.first().copied()?) || command.get(1) != Some(&"build") {
        return None;
    }
    let package = command_value(command, "-p", "--package")?;
    let bin = command_value(command, "--bin", "--bin")
        .map(str::to_string)
        .or_else(|| default_bin_for_package(package).map(str::to_string))?;
    Some(RustBinRequirement {
        package: package.to_string(),
        bin,
        features: command_features(command),
        all_features: command.contains(&"--all-features"),
    })
}

fn parse_cargo_test_requirement(command: &[&str]) -> Option<RustTestRequirement> {
    if !is_cargo_command(command.first().copied()?) || command.get(1) != Some(&"test") {
        return None;
    }
    let package = command_value(command, "-p", "--package")?;
    let test_target = command_value(command, "--test", "--test")?;
    Some(RustTestRequirement {
        package: package.to_string(),
        test_target: test_target.to_string(),
        features: command_features(command),
        all_features: command.contains(&"--all-features"),
    })
}

fn is_cargo_command(command: &str) -> bool {
    command == "cargo"
        || command.ends_with("/repo-cargo")
        || command == "{repo_root}/scripts/repo-cargo"
}

fn command_value<'a>(command: &'a [&str], short: &str, long: &str) -> Option<&'a str> {
    command.windows(2).find_map(|window| {
        let key = window[0];
        (key == short || key == long).then_some(window[1])
    })
}

fn command_features(command: &[&str]) -> BTreeSet<String> {
    command_value(command, "--features", "--features")
        .map(split_features)
        .unwrap_or_default()
}

fn split_features(features: &str) -> BTreeSet<String> {
    features
        .split(',')
        .map(str::trim)
        .filter(|feature| !feature.is_empty())
        .map(str::to_string)
        .collect()
}

fn command_mentions_node_setup(command: &[&str]) -> bool {
    let command_text = command.join(" ");
    command_text.contains("npm")
        || command_text.contains("playwright")
        || command_text.contains("sdks/web")
}

fn command_mentions_python_setup(command: &[&str]) -> bool {
    command.join(" ").contains("pip install")
}

fn default_bin_for_package(package: &str) -> Option<&'static str> {
    match package {
        "rkat" => Some("rkat"),
        "meerkat-rpc" => Some("rkat-rpc"),
        "meerkat-rest" => Some("rkat-rest"),
        "meerkat-mcp-server" => Some("rkat-mcp"),
        _ => None,
    }
}

fn package_for_bin(bin: &str) -> Option<&'static str> {
    match bin {
        "rkat" => Some("rkat"),
        "rkat-rpc" => Some("meerkat-rpc"),
        "rkat-rest" => Some("meerkat-rest"),
        "rkat-mcp" => Some("meerkat-mcp-server"),
        _ => None,
    }
}

fn rkat_test_bin_env_name(bin: &str) -> String {
    format!(
        "RKAT_TEST_BIN_{}",
        bin.replace('-', "_").to_ascii_uppercase()
    )
}

fn bin_from_rkat_test_bin_env(key: &str) -> Option<String> {
    key.strip_prefix("RKAT_TEST_BIN_")
        .map(|name| name.to_ascii_lowercase().replace('_', "-"))
}

fn binary_from_artifact_path_template(value: &str) -> Option<String> {
    ["rkat-rpc", "rkat-rest", "rkat-mcp", "rkat"]
        .iter()
        .find(|binary| value.contains(*binary))
        .map(|binary| (*binary).to_string())
}

fn rust_test_manifest_key(package: &str, test_target: &str) -> String {
    format!("{package}:{test_target}")
}

fn run_label(spec: &Spec) -> String {
    match spec.id {
        Some(id) => format!("{id:02} {}", spec.title),
        None => spec.title.to_string(),
    }
}

async fn run_spec(spec: &'static Spec) -> Result<(), String> {
    run_spec_with_mode(spec, ExecutionMode::from_env()?, None).await
}

async fn run_spec_with_mode(
    spec: &'static Spec,
    execution_mode: ExecutionMode,
    manifest: Option<&ArtifactManifest>,
) -> Result<(), String> {
    let spec_started = Instant::now();
    eprintln!("e2e lane start: {}", run_label(spec));
    let owned_manifest;
    let manifest = match (execution_mode, manifest) {
        (ExecutionMode::Cargo, _) => None,
        (ExecutionMode::Prebuilt, Some(manifest)) => Some(manifest),
        (ExecutionMode::Prebuilt, None) => {
            owned_manifest = ArtifactManifest::from_env()?;
            Some(&owned_manifest)
        }
    };
    if let Some(message) = prereq_failure(spec, execution_mode) {
        if strict_prereqs_for(spec) {
            return Err(format!("{}: {message}", run_label(spec)));
        }
        eprintln!("skipping {}: {message}", run_label(spec));
        return Ok(());
    }

    let cwd = workspace_root().join(spec.cwd);
    let scenario_target_dir = scenario_cargo_target_dir(spec)?;
    let env_overrides = match scenario_env(spec, &scenario_target_dir, execution_mode, manifest) {
        Ok(env_overrides) => env_overrides,
        Err(error) => {
            clean_scenario_target_dir_if_requested(spec, &scenario_target_dir);
            return Err(error);
        }
    };
    let commands = match build_commands_for_mode(spec, execution_mode, manifest) {
        Ok(commands) => commands,
        Err(error) => {
            clean_scenario_target_dir_if_requested(spec, &scenario_target_dir);
            return Err(error);
        }
    };

    let result = async {
        for pre_command in commands.pre_commands {
            run_pre_command(
                CommandEntry {
                    spec,
                    command: pre_command,
                },
                &cwd,
                &env_overrides,
            )
            .await?;
        }

        // macOS 26.3.1+ `codeSigningMonitor=2` SIGKILLs adhoc/linker-signed
        // binaries whose content hash was invalidated after signing (which
        // happens when any cargo invocation re-links between scenario runs).
        // Re-sign every `CARGO_BIN_EXE_*` binary with a fresh adhoc signature
        // so the scenario can `exec` them cleanly. No-op on non-macOS.
        ensure_binary_signatures_fresh(spec, &env_overrides).await;

        let completed =
            run_command(&commands.command, &cwd, &env_overrides, spec.timeout_secs).await?;
        // Keep the scenario's own output on a passing run too: its journaled
        // timings and verdict lines (the GPT_LIVE_* records, seed shapes,
        // delegation durations) are how flake rates and timing distributions
        // are read from an invocation, not only from its failures.
        eprintln!(
            "e2e scenario output ({}):\n{}",
            run_label(spec),
            completed.output
        );
        if let Some(problem) = analyze_success_output(commands.output_policy, &completed.output) {
            return Err(format!(
                "{}: {} ({problem})",
                run_label(spec),
                command_display(&commands.command)
            ));
        }

        Ok(())
    }
    .await;
    clean_scenario_target_dir_if_requested(spec, &scenario_target_dir);
    eprintln!(
        "e2e lane done: {} in {:.3}s",
        run_label(spec),
        spec_started.elapsed().as_secs_f64()
    );
    result
}

#[allow(clippy::await_holding_lock)] // Lock is explicitly dropped before await
async fn run_pre_command(
    entry: CommandEntry,
    cwd: &Path,
    env_overrides: &[(String, String)],
) -> Result<(), String> {
    let _shared_lock = match pre_command_lock_mode_parts(&entry.command) {
        CommandLockMode::ScenarioLocal => None,
        CommandLockMode::Shared => {
            Some(acquire_shared_pre_command_lock(&entry.command, cwd).await?)
        }
    };
    let env_signature = env_overrides
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n");
    let key = format!(
        "{}::{}::{}",
        cwd.display(),
        command_display_with_env(&entry.command, env_overrides),
        env_signature
    );
    loop {
        let mut completed = completed_pre_commands().lock().unwrap();
        match completed.get(&key) {
            Some(PreCommandState::Done) => return Ok(()),
            Some(PreCommandState::Failed(error)) => return Err(error.clone()),
            Some(PreCommandState::Running) => {
                drop(completed);
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            None => {
                completed.insert(key.clone(), PreCommandState::Running);
                break;
            }
        }
    }

    let result = run_command(&entry.command, cwd, env_overrides, entry.spec.timeout_secs)
        .await
        .map(|_| ());
    let mut completed = completed_pre_commands().lock().unwrap();
    match &result {
        Ok(()) => {
            completed.insert(key, PreCommandState::Done);
        }
        Err(error) => {
            completed.insert(key, PreCommandState::Failed(error.clone()));
        }
    }
    result
}

struct SharedPreCommandLock {
    path: PathBuf,
}

impl Drop for SharedPreCommandLock {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.path) {
            eprintln!(
                "warning: failed to release e2e shared pre-command lock {}: {error}",
                self.path.display()
            );
        }
    }
}

#[cfg(test)]
fn pre_command_lock_mode(command: &[&str]) -> CommandLockMode {
    pre_command_lock_mode_parts(
        &command
            .iter()
            .map(|part| (*part).to_string())
            .collect::<Vec<_>>(),
    )
}

fn pre_command_lock_mode_parts(command: &[String]) -> CommandLockMode {
    if command
        .iter()
        .any(|part| part.contains("{cargo_target_dir}"))
        || command.first().map(String::as_str) == Some("cargo")
    {
        return CommandLockMode::ScenarioLocal;
    }

    let command_text = command.join(" ");
    if command_text.contains("npm")
        || command_text.contains("pip install")
        || command_text.contains("playwright install")
    {
        return CommandLockMode::Shared;
    }

    CommandLockMode::ScenarioLocal
}

async fn acquire_shared_pre_command_lock(
    command: &[String],
    cwd: &Path,
) -> Result<SharedPreCommandLock, String> {
    let base = cargo_target_dir()
        .unwrap_or_else(|_| workspace_root().join("target"))
        .join("e2e-lanes")
        .join("locks")
        .join("shared-precommands");
    std::fs::create_dir_all(&base)
        .map_err(|error| format!("failed to create e2e pre-command lock root: {error}"))?;
    let lock_name = shared_pre_command_lock_name(command, cwd);
    let lock_path = base.join(format!("{lock_name}.lock"));
    let timeout_secs = std::env::var("MEERKAT_E2E_PRECOMMAND_LOCK_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(1800);
    let stale_secs = std::env::var("MEERKAT_E2E_PRECOMMAND_LOCK_STALE_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(3600);
    let started = Instant::now();

    loop {
        match std::fs::create_dir(&lock_path) {
            Ok(()) => {
                let owner = format!(
                    "pid={}\ncommand={}\ncwd={}\n",
                    std::process::id(),
                    command.join(" "),
                    cwd.display()
                );
                let _ = std::fs::write(lock_path.join("owner.txt"), owner);
                return Ok(SharedPreCommandLock { path: lock_path });
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                remove_stale_shared_pre_command_lock(&lock_path, stale_secs);
                if started.elapsed().as_secs() > timeout_secs {
                    return Err(format!(
                        "timed out after {timeout_secs}s waiting for e2e shared pre-command lock {} ({})",
                        lock_path.display(),
                        command.join(" ")
                    ));
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(error) => {
                return Err(format!(
                    "failed to acquire e2e shared pre-command lock {}: {error}",
                    lock_path.display()
                ));
            }
        }
    }
}

fn shared_pre_command_lock_name(command: &[String], cwd: &Path) -> String {
    let key = format!("{} {}", cwd.display(), command.join(" "));
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    let prefix = sanitize_artifact_key(&key)
        .chars()
        .take(80)
        .collect::<String>()
        .trim_matches('-')
        .to_string();
    format!("{prefix}-{:016x}", hasher.finish())
}

fn remove_stale_shared_pre_command_lock(lock_path: &Path, stale_secs: u64) {
    let Ok(metadata) = std::fs::metadata(lock_path) else {
        return;
    };
    let Ok(modified) = metadata.modified() else {
        return;
    };
    let Ok(age) = modified.elapsed() else {
        return;
    };
    if age.as_secs() <= stale_secs {
        return;
    }
    if let Err(error) = std::fs::remove_dir_all(lock_path) {
        eprintln!(
            "warning: failed to remove stale e2e shared pre-command lock {}: {error}",
            lock_path.display()
        );
    }
}

async fn run_command(
    command: &[String],
    cwd: &Path,
    env_overrides: &[(String, String)],
    timeout_secs: u64,
) -> Result<CompletedCommand, String> {
    let argv = normalize_command_with_env_parts(command, env_overrides);
    let display = argv.join(" ");
    let started = Instant::now();
    eprintln!("e2e command start: {display}");
    let mut child = Command::new(&argv[0]);
    child
        .args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if Path::new(&argv[0]) == repo_cargo() {
        for (key, _) in std::env::vars_os() {
            if inherited_cargo_build_context(&key) {
                child.env_remove(key);
            }
        }
    }
    for (key, value) in env_overrides {
        child.env(key, value);
    }
    // The command leads a process group of its own, and dropping it (on a
    // timeout, or when this future is dropped) kills that whole group:
    // repo-cargo runs cargo and rustc as its descendants, which killing the
    // direct child alone would leave running. Its own group is out of reach
    // of a signal sent to the harness's group (Ctrl-C, nextest's forwarding),
    // and a signal-killed harness runs no destructors, so the group is also
    // registered with the interrupt handler, which kills it then.
    #[cfg(unix)]
    {
        ensure_interrupt_handler();
        child.process_group(0);
    }
    child.kill_on_drop(true);
    let (child, mut group) = ProcessGroupKillOnDrop::spawn(&mut child)
        .map_err(|error| format!("failed to run {display}: {error}"))?;

    let output = timeout(Duration::from_secs(timeout_secs), child.wait_with_output())
        .await
        .map_err(|_| {
            format!(
                "command timed out after {timeout_secs}s in {:.3}s: {display}",
                started.elapsed().as_secs_f64()
            )
        })?
        .map_err(|error| format!("failed to run {display}: {error}"))?;
    // The command exited and closed its output: what it left running is its
    // own business.
    group.disarm();
    let elapsed = started.elapsed();

    let combined = combine_output(&output.stdout, &output.stderr);
    if !output.status.success() {
        return Err(format!(
            "command failed after {:.3}s (exit {:?}): {}\n{}",
            elapsed.as_secs_f64(),
            output.status.code(),
            display,
            combined
        ));
    }
    eprintln!(
        "e2e command done: {display} in {:.3}s",
        elapsed.as_secs_f64()
    );

    Ok(CompletedCommand { output: combined })
}

/// Kills a spawned command's process group when dropped, unless disarmed,
/// and keeps it registered with the interrupt handler while it is armed.
/// The group id is the command's pid, captured at spawn (the command leads
/// its own group, see [`run_command`]).
struct ProcessGroupKillOnDrop {
    pgid: Option<u32>,
}

impl ProcessGroupKillOnDrop {
    /// Spawn `command` and register its group under one hold of the registry
    /// lock. The interrupt handler holds that lock from the moment it takes
    /// the registry until the process exits, so a command either spawns and
    /// registers before the handler reads the registry (and is killed with
    /// the rest) or never spawns at all: none escapes between spawn and
    /// registration.
    fn spawn(command: &mut Command) -> std::io::Result<(tokio::process::Child, Self)> {
        #[cfg(unix)]
        {
            let mut groups = live_command_groups();
            let child = command.spawn()?;
            let pgid = child.id();
            if let Some(pgid) = pgid {
                groups.insert(pgid);
            }
            Ok((child, Self { pgid }))
        }
        #[cfg(not(unix))]
        {
            Ok((command.spawn()?, Self { pgid: None }))
        }
    }

    fn disarm(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            live_command_groups().remove(&pgid);
        }
        self.pgid = None;
    }
}

impl Drop for ProcessGroupKillOnDrop {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.take() {
            // Kill under the registry lock: the interrupt handler, which
            // holds it through its own kill loop and exit, sees this group
            // either still registered or already killed.
            let mut groups = live_command_groups();
            kill_process_groups(&BTreeSet::from([pgid]));
            groups.remove(&pgid);
        }
    }
}

/// Process groups of lane commands still running (see [`run_command`]).
#[cfg(unix)]
static LIVE_COMMAND_GROUPS: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

#[cfg(unix)]
fn live_command_groups() -> std::sync::MutexGuard<'static, BTreeSet<u32>> {
    LIVE_COMMAND_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// SIGKILL every group in `pgids`. A group already gone (ESRCH) and a
/// refused signal (EPERM, or any other error) are logged: either means the
/// group was not killed here.
#[cfg(unix)]
fn kill_process_groups(pgids: &BTreeSet<u32>) {
    use nix::sys::signal::{Signal, killpg};
    for pgid in pgids {
        let Some(group) = i32::try_from(*pgid)
            .ok()
            .filter(|pgid| *pgid > 1)
            .map(nix::unistd::Pid::from_raw)
        else {
            eprintln!("warning: e2e command group id {pgid} is not a killable process group");
            continue;
        };
        match killpg(group, Signal::SIGKILL) {
            Ok(()) => {}
            Err(nix::errno::Errno::ESRCH) => {
                eprintln!("e2e command group {pgid} had already exited (ESRCH)");
            }
            Err(error) => {
                eprintln!(
                    "warning: cannot kill e2e command group {pgid} ({error}); it may keep running"
                );
            }
        }
    }
}

/// Install, once per process and before the first command spawns, the
/// handler that runs when the harness is interrupted (SIGINT, SIGTERM or
/// SIGHUP): it kills every registered command group, then exits as that
/// signal would have (status 128 plus the signal number). It runs on a thread
/// with a runtime of its own, so it outlives any one test's runtime.
///
/// The handler holds the registry lock from the moment it reads the registry
/// through `process::exit`. A lane command that exits because its group was
/// killed then cannot let the harness finish first: the command's
/// [`ProcessGroupKillOnDrop`] disarms (or drops) under the same lock, so the
/// test that ran it blocks there until the process exits with the signal's
/// status, never with the status of a harness that ran to completion.
#[cfg(unix)]
fn ensure_interrupt_handler() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let spawned = std::thread::Builder::new()
            .name("e2e-interrupt".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = ready_tx.send(Err(error.to_string()));
                        return;
                    }
                };
                runtime.block_on(async move {
                    use tokio::signal::unix::{SignalKind, signal};
                    let registered = signal(SignalKind::interrupt()).and_then(|interrupt| {
                        Ok((
                            interrupt,
                            signal(SignalKind::terminate())?,
                            signal(SignalKind::hangup())?,
                        ))
                    });
                    let (mut interrupt, mut terminate, mut hangup) = match registered {
                        Ok(signals) => signals,
                        Err(error) => {
                            let _ = ready_tx.send(Err(error.to_string()));
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    let signal_number = tokio::select! {
                        _ = interrupt.recv() => 2,
                        _ = terminate.recv() => 15,
                        _ = hangup.recv() => 1,
                    };
                    let groups = live_command_groups();
                    kill_process_groups(&groups);
                    std::process::exit(128 + signal_number);
                });
            });
        let ready = match spawned {
            Ok(_) => ready_rx
                .recv()
                .unwrap_or_else(|_| Err("the interrupt handler thread ended".to_string())),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = ready {
            eprintln!(
                "e2e interrupt handler not installed ({error}); an interrupted run may leave lane commands running"
            );
        }
    });
}

fn inherited_cargo_build_context(key: &std::ffi::OsStr) -> bool {
    let key = key.to_string_lossy();
    key == "CARGO"
        || key == "CARGO_MANIFEST_DIR"
        || key.starts_with("CARGO_PKG_")
        || key.starts_with("CARGO_BIN_EXE_")
}

fn build_commands_for_mode(
    spec: &'static Spec,
    execution_mode: ExecutionMode,
    manifest: Option<&ArtifactManifest>,
) -> Result<BuiltCommands, String> {
    let output_policy = match spec.command {
        CommandSpec::CargoTest { .. } => OutputPolicy::CargoTest,
        CommandSpec::Pytest { .. } => OutputPolicy::Pytest,
        CommandSpec::NodeTest { .. } => OutputPolicy::NodeTest,
        CommandSpec::Raw { output_policy, .. } => output_policy,
    };

    let command = match (execution_mode, spec.command) {
        (
            ExecutionMode::Prebuilt,
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                ..
            },
        ) => {
            let manifest = manifest.ok_or_else(|| {
                "prebuilt command generation requires an artifact manifest".to_string()
            })?;
            vec![
                manifest
                    .rust_test(package, test_target)?
                    .display()
                    .to_string(),
                test_name.to_string(),
                "--ignored".to_string(),
                "--nocapture".to_string(),
            ]
        }
        (ExecutionMode::Prebuilt, CommandSpec::Raw { argv, .. })
            if parse_cargo_test_requirement(argv).is_some() =>
        {
            let manifest = manifest.ok_or_else(|| {
                "prebuilt command generation requires an artifact manifest".to_string()
            })?;
            prebuilt_raw_cargo_test_command(argv, manifest)?
        }
        (ExecutionMode::Prebuilt, CommandSpec::Raw { argv, .. }) if is_raw_cargo_command(argv) => {
            return Err(format!(
                "prebuilt execution does not support raw cargo command for {}: {}",
                run_label(spec),
                argv.join(" ")
            ));
        }
        (
            _,
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            },
        ) => {
            let mut command = vec!["cargo", "test", "-p", package];
            if all_features {
                command.push("--all-features");
            }
            if !features.is_empty() {
                command.push("--features");
                command.push(Box::leak(features.join(",").into_boxed_str()));
            }
            command.extend([
                "--test",
                test_target,
                test_name,
                "--",
                "--ignored",
                "--nocapture",
            ]);
            with_package_test_features(command.into_iter().map(str::to_string).collect())
        }
        (
            _,
            CommandSpec::Pytest {
                test_file,
                test_name,
            },
        ) => vec![
            compatible_python_bin().unwrap_or("python3"),
            "-m",
            "pytest",
            "-v",
            Box::leak(format!("{test_file}::{test_name}").into_boxed_str()),
        ]
        .into_iter()
        .map(str::to_string)
        .collect(),
        (
            _,
            CommandSpec::NodeTest {
                test_file,
                test_name,
            },
        ) => vec![
            "node".to_string(),
            "--test".to_string(),
            "--test-name-pattern".to_string(),
            test_name.to_string(),
            test_file.to_string(),
        ],
        (_, CommandSpec::Raw { argv, .. }) => {
            let command = argv.iter().map(|part| (*part).to_string()).collect();
            if parse_cargo_test_requirement(argv).is_some() {
                with_package_test_features(command)
            } else {
                command
            }
        }
    };

    let pre_commands = spec
        .pre_commands
        .iter()
        .filter(|command| {
            !matches!(execution_mode, ExecutionMode::Prebuilt)
                || !pre_command_replaced_by_manifest_artifact(command)
        })
        .map(|command| command.iter().map(|part| (*part).to_string()).collect())
        .collect();

    Ok(BuiltCommands {
        pre_commands,
        command,
        output_policy,
    })
}

/// The test features of every workspace package that declares any: the
/// features its `[package.metadata.meerkat.standalone-tests]` lists, then
/// `workspace-tests` when it declares that feature (the definition is
/// scripts/ci-products.mjs testFeaturesOf). No dev-dependency turns them on,
/// so a Cargo-mode `cargo test -p PACKAGE` here passes them, as every test
/// command in the repository does: without them the tests they gate compile
/// out, and code that uses an item they gate does not compile. The
/// `package_test_features_match_cargo_metadata` test keeps this table equal
/// to cargo metadata.
const PACKAGE_TEST_FEATURES: &[(&str, &[&str])] = &[
    ("machine-dsl-tests", &["transition-exclusivity-checks"]),
    (
        "meerkat",
        &[
            "local-authorization",
            "session-store",
            "session-compaction",
            "jsonl-store",
            "memory-store",
            "memory-store-session",
            "comms",
            "mcp",
            "skills",
            "schedule",
            "workgraph",
            "atif",
            "workspace-tests",
        ],
    ),
    ("meerkat-auth-core", &["workspace-tests"]),
    (
        "meerkat-authorization",
        &["transition-exclusivity-checks", "workspace-tests"],
    ),
    ("meerkat-comms", &["workspace-tests"]),
    ("meerkat-core", &["workspace-tests"]),
    ("meerkat-llm-core", &["workspace-tests"]),
    (
        "meerkat-machine-dsl-core",
        &["transition-exclusivity-checks"],
    ),
    (
        "meerkat-machine-kernels",
        &[
            "test-oracle",
            "transition-exclusivity-checks",
            "typed-records",
        ],
    ),
    ("meerkat-machine-schema", &["transition-exclusivity-checks"]),
    ("meerkat-mcp", &["workspace-tests"]),
    (
        "meerkat-mob",
        &["transition-exclusivity-checks", "test-support"],
    ),
    ("meerkat-openai", &["workspace-tests"]),
    ("meerkat-rpc", &["workspace-tests"]),
    (
        "meerkat-runtime",
        &[
            "transition-exclusivity-checks",
            "test-support",
            "sqlite-store",
            "live",
            "local-authorization",
        ],
    ),
];

fn package_test_features(package: &str) -> &'static [&'static str] {
    PACKAGE_TEST_FEATURES
        .iter()
        .find_map(|(name, features)| (*name == package).then_some(*features))
        .unwrap_or(&[])
}

/// A `cargo test -p PACKAGE ...` command with the package's test features
/// added to its `--features` (or after the package when it names none).
fn with_package_test_features(mut command: Vec<String>) -> Vec<String> {
    let cargo_end = command
        .iter()
        .position(|part| part == "--")
        .unwrap_or(command.len());
    let Some(at) = command[..cargo_end]
        .iter()
        .position(|part| part == "-p" || part == "--package")
    else {
        return command;
    };
    let Some(package) = command.get(at + 1).cloned() else {
        return command;
    };
    let test_features = package_test_features(&package);
    if test_features.is_empty() {
        return command;
    }
    match command[..cargo_end]
        .iter()
        .position(|part| part == "--features")
    {
        Some(features_at) if features_at + 1 < cargo_end => {
            let mut features = split_features(&command[features_at + 1])
                .into_iter()
                .collect::<Vec<_>>();
            for feature in test_features {
                if !features.iter().any(|existing| existing == feature) {
                    features.push((*feature).to_string());
                }
            }
            command[features_at + 1] = features.join(",");
        }
        _ => {
            command.splice(
                at + 2..at + 2,
                ["--features".to_string(), test_features.join(",")],
            );
        }
    }
    command
}

fn prebuilt_raw_cargo_test_command(
    argv: &[&str],
    manifest: &ArtifactManifest,
) -> Result<Vec<String>, String> {
    let requirement = parse_cargo_test_requirement(argv)
        .ok_or_else(|| format!("cannot derive prebuilt rust test from {}", argv.join(" ")))?;
    let mut command = vec![
        manifest
            .rust_test(&requirement.package, &requirement.test_target)?
            .display()
            .to_string(),
    ];
    let mut after_test_target = false;
    let mut after_harness_separator = false;
    let mut skip_next = false;
    for (index, part) in argv.iter().enumerate().skip(2) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if *part == "--" {
            after_harness_separator = true;
            continue;
        }
        if after_harness_separator {
            command.push((*part).to_string());
            continue;
        }
        if after_test_target {
            if !part.starts_with('-') {
                command.push((*part).to_string());
            }
            continue;
        }
        if matches!(*part, "-p" | "--package" | "--features" | "--test") {
            skip_next = true;
            if *part == "--test" {
                after_test_target = true;
            }
            continue;
        }
        if *part == "--all-features" {
            continue;
        }
        if index + 1 == argv.len() && !part.starts_with('-') {
            command.push((*part).to_string());
        }
    }
    Ok(command)
}

fn pre_command_replaced_by_manifest_artifact(command: &[&str]) -> bool {
    if parse_cargo_build_requirement(command).is_some() {
        return true;
    }
    let text = command.join(" ");
    text.contains("{cargo_target_dir}/e2e-bins")
        || (command.first() == Some(&"cp") && text.contains("{cargo_target_dir}/debug/"))
        || command_mentions_node_setup(command)
        || command_mentions_python_setup(command)
}

fn is_raw_cargo_command(argv: &[&str]) -> bool {
    argv.first().copied().is_some_and(is_cargo_command)
}

fn normalize_command(command: &[String]) -> Vec<String> {
    let cargo_target_dir = cargo_target_dir().unwrap_or_else(|_| workspace_root().join("target"));
    normalize_command_parts_with_target_dir(command, &cargo_target_dir)
}

#[cfg(test)]
fn normalize_command_with_env(command: &[&str], env_overrides: &[(String, String)]) -> Vec<String> {
    let command = command
        .iter()
        .map(|part| (*part).to_string())
        .collect::<Vec<_>>();
    normalize_command_with_env_parts(&command, env_overrides)
}

fn normalize_command_with_env_parts(
    command: &[String],
    env_overrides: &[(String, String)],
) -> Vec<String> {
    let cargo_target_dir = env_value(env_overrides, "CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .or_else(|| cargo_target_dir().ok())
        .unwrap_or_else(|| workspace_root().join("target"));
    normalize_command_parts_with_target_dir(command, &cargo_target_dir)
}

fn normalize_command_parts_with_target_dir(
    command: &[String],
    cargo_target_dir: &Path,
) -> Vec<String> {
    let repo_root = workspace_root().display().to_string();
    let cargo_target_dir = cargo_target_dir.display().to_string();
    let mut argv = command
        .iter()
        .map(|part| {
            part.replace("{repo_root}", &repo_root)
                .replace("{cargo_target_dir}", &cargo_target_dir)
        })
        .collect::<Vec<_>>();
    if argv.first().map(|part| part.as_str()) == Some("cargo") {
        argv[0] = repo_cargo().display().to_string();
    }
    argv
}

fn env_value<'a>(env_overrides: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env_overrides
        .iter()
        .find_map(|(env_key, value)| (env_key == key).then_some(value.as_str()))
}

fn combine_output(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    match (stdout.trim(), stderr.trim()) {
        ("", "") => String::new(),
        (_, "") => stdout.into_owned(),
        ("", _) => stderr.into_owned(),
        _ => format!("{stdout}\n--- stderr ---\n{stderr}"),
    }
}

fn analyze_success_output(output_policy: OutputPolicy, output: &str) -> Option<&'static str> {
    let lower = output.to_ascii_lowercase();
    match output_policy {
        OutputPolicy::CargoTest => {
            if lower.contains("running 0 tests") {
                return Some("cargo executed 0 tests");
            }
            let Some(summary) = lower.lines().find(|line| line.contains("test result:")) else {
                return Some("cargo output did not include a test summary");
            };
            if summary.contains(" 0 passed;") {
                return Some("cargo reported 0 passed tests");
            }
            None
        }
        OutputPolicy::Pytest => {
            if lower.contains("no tests ran") {
                return Some("pytest executed 0 tests");
            }
            if lower.contains(" skipped") || lower.contains(" deselected") {
                return Some("pytest skipped or deselected the requested scenario");
            }
            if !lower.contains(" passed") {
                return Some("pytest output did not report a passed test");
            }
            None
        }
        OutputPolicy::NodeTest => {
            let has_zero_tests =
                lower.contains("# tests 0") || lower.lines().any(|line| line.contains("tests 0"));
            if has_zero_tests {
                return Some("node executed 0 tests");
            }
            let has_pass = lower.lines().any(|line| {
                line.starts_with("# pass ")
                    || line.starts_with("ℹ pass ")
                    || line.contains(" pass 1")
                    || line.contains(" pass 2")
                    || line.contains(" pass 3")
                    || line.contains(" pass 4")
                    || line.contains(" pass 5")
            });
            if !has_pass {
                return Some("node output did not report a passed test");
            }
            None
        }
        OutputPolicy::ExitOnly => None,
    }
}

fn prereq_failure(spec: &Spec, execution_mode: ExecutionMode) -> Option<String> {
    let mut failures = Vec::new();
    for group in spec.required_env {
        if group
            .iter()
            .all(|name| std::env::var(name).map_or(true, |value| value.is_empty()))
        {
            let message = if group.len() == 1 {
                format!("missing env {}", group[0])
            } else {
                format!("missing one of {}", group.join(" / "))
            };
            failures.push(message);
        }
    }
    for binary in spec.required_bins {
        if matches!(execution_mode, ExecutionMode::Prebuilt) && *binary == "cargo" {
            continue;
        }
        if *binary == "python3" {
            if compatible_python_bin().is_none() {
                failures.push("missing compatible python >=3.10".to_string());
            }
            continue;
        }
        if *binary == "cargo" {
            if !repo_cargo().exists() {
                failures.push(format!(
                    "missing repo cargo wrapper {}",
                    repo_cargo().display()
                ));
            }
            continue;
        }
        if std::process::Command::new(binary)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            failures.push(format!("missing binary {binary}"));
        }
    }

    if failures.is_empty() {
        None
    } else {
        Some(failures.join("; "))
    }
}

fn scenario_env(
    spec: &Spec,
    cargo_target_dir: &Path,
    execution_mode: ExecutionMode,
    manifest: Option<&ArtifactManifest>,
) -> Result<Vec<(String, String)>, String> {
    let mut env = BTreeMap::new();
    std::fs::create_dir_all(cargo_target_dir).map_err(|error| {
        format!(
            "failed to create scenario cargo target dir {}: {error}",
            cargo_target_dir.display()
        )
    })?;
    env.insert(
        "CARGO_TARGET_DIR".to_string(),
        cargo_target_dir.display().to_string(),
    );
    if !matches!(spec.lane, Lane::System) {
        env.insert(
            "RUST_LANE_ID".to_string(),
            format!("e2e-{}", scenario_artifact_key(spec)),
        );
    }
    // macOS 26.3.1+ `codeSigningMonitor=2` can SIGKILL adhoc/linker-signed
    // binaries whose signature is invalidated while dyld is loading them,
    // which happens when the outer `cargo test` or sibling scenarios
    // incrementally re-link the binary between signing and scenario
    // spawn. `CARGO_INCREMENTAL=0` discourages such re-links without
    // altering the target-dir layout (scenarios with `cp` pre-commands
    // assume `{cargo_target_dir}/debug/` holds the built binaries).
    // The primary repair — stripping xattrs + re-signing — lives in
    // [`ensure_binary_signatures_fresh`] and is applied just before
    // the scenario's main command runs.
    env.entry("CARGO_INCREMENTAL".to_string())
        .or_insert_with(|| "0".to_string());
    // Live/mob-heavy tests recursively drive the runtime through many
    // layered async frames (spawn → wire → retire → destroy) which can
    // exceed the default 2 MiB main-thread stack under debug builds.
    // Default-raise to 32 MiB for every spec; scenarios can still
    // override by setting their own `RUST_MIN_STACK` in `spec.env`.
    env.entry("RUST_MIN_STACK".to_string())
        .or_insert_with(|| (32 * 1024 * 1024).to_string());
    for (key, value) in spec.env {
        env.insert((*key).to_string(), expand_template(value, cargo_target_dir));
    }
    for binary in spec.cargo_bin_env {
        env.insert(
            format!("CARGO_BIN_EXE_{binary}"),
            cargo_target_dir
                .join("debug")
                .join(platform_binary_name(binary))
                .display()
                .to_string(),
        );
    }
    if matches!(execution_mode, ExecutionMode::Prebuilt) {
        let manifest = manifest.ok_or_else(|| {
            "prebuilt scenario environment requires an artifact manifest".to_string()
        })?;
        apply_prebuilt_manifest_env(spec, &mut env, manifest)?;
    }
    if matches!(spec.command, CommandSpec::Pytest { .. })
        && let Some(python) = compatible_python_bin()
    {
        env.insert("MEERKAT_PYTHON_BIN".to_string(), python.to_string());
    }
    Ok(env.into_iter().collect())
}

fn apply_prebuilt_manifest_env(
    spec: &Spec,
    env: &mut BTreeMap<String, String>,
    manifest: &ArtifactManifest,
) -> Result<(), String> {
    for (binary, path) in &manifest.rust_bins {
        let path = path.display().to_string();
        env.insert(format!("CARGO_BIN_EXE_{binary}"), path.clone());
        env.insert(rkat_test_bin_env_name(binary), path);
    }

    for binary in spec.cargo_bin_env {
        let path = manifest.rust_bin(binary)?.display().to_string();
        env.insert(format!("CARGO_BIN_EXE_{binary}"), path.clone());
        env.insert(rkat_test_bin_env_name(binary), path);
    }

    for (key, value) in spec.env {
        if key.starts_with("RKAT_TEST_BIN_") {
            if let Some(binary) = bin_from_rkat_test_bin_env(key) {
                env.insert(
                    (*key).to_string(),
                    manifest.rust_bin(&binary)?.display().to_string(),
                );
            }
        } else if *key == "MEERKAT_BIN_PATH"
            && let Some(binary) = binary_from_artifact_path_template(value)
        {
            env.insert(
                (*key).to_string(),
                manifest.rust_bin(&binary)?.display().to_string(),
            );
        }
    }

    Ok(())
}

fn clean_scenario_target_dir_if_requested(spec: &Spec, cargo_target_dir: &Path) {
    if !clean_e2e_scenario_targets_enabled() || !cargo_target_dir.exists() {
        return;
    }
    if matches!(spec.lane, Lane::System) {
        return;
    }
    if let Err(error) = std::fs::remove_dir_all(cargo_target_dir) {
        eprintln!(
            "failed to clean e2e scenario target for {} at {}: {error}",
            run_label(spec),
            cargo_target_dir.display()
        );
    }
}

fn scenario_cargo_target_dir(spec: &Spec) -> Result<PathBuf, String> {
    if matches!(spec.lane, Lane::System) {
        // System-lane wrappers are serialized in-process, so their nested cargo
        // invocations can safely reuse the lane's normal target dir. That lets
        // CI prebuild/clippy steps feed the e2e-system lane instead of forcing
        // a second copy of the same artifacts under e2e-lanes/.
        return cargo_target_dir();
    }
    Ok(cargo_target_dir()?
        .join("e2e-lanes")
        .join(source_revision_key())
        .join(scenario_artifact_key(spec)))
}

fn source_revision_key() -> String {
    static SOURCE_REVISION: OnceLock<String> = OnceLock::new();
    SOURCE_REVISION
        .get_or_init(|| {
            std::process::Command::new("git")
                .args(["rev-parse", "--short=12", "HEAD"])
                .current_dir(workspace_root())
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .map(|revision| sanitize_artifact_key(revision.trim()))
                .filter(|revision| !revision.is_empty())
                .unwrap_or_else(|| "worktree".to_string())
        })
        .clone()
}

fn scenario_artifact_key(spec: &Spec) -> String {
    let base = match spec.id {
        Some(id) => format!("scenario-{id:02}"),
        None => run_label(spec),
    };
    sanitize_artifact_key(&base)
}

fn sanitize_artifact_key(value: &str) -> String {
    let mut key = String::with_capacity(value.len());
    let mut last_was_dash = false;
    for character in value.chars() {
        if character.is_ascii_alphanumeric() {
            key.push(character.to_ascii_lowercase());
            last_was_dash = false;
        } else if !last_was_dash {
            key.push('-');
            last_was_dash = true;
        }
    }
    key.trim_matches('-').to_string()
}

fn expand_template(value: &str, cargo_target_dir: &Path) -> String {
    value
        .replace("{repo_root}", &workspace_root().display().to_string())
        .replace(
            "{cargo_target_dir}",
            &cargo_target_dir.display().to_string(),
        )
}

fn platform_binary_name(name: &str) -> String {
    if cfg!(windows) && !name.ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Sanitize every advertised test binary (`CARGO_BIN_EXE_*` and
/// `RKAT_TEST_BIN_*`) so it can be `exec`d on macOS 26.3.1+.
///
/// Background: macOS 26.3 tightens two loader gates on locally-built
/// binaries:
///
/// 1. **Code signing**: `codeSigningMonitor=2` refuses to load an
///    adhoc/linker-signed binary whose on-disk content hash no longer
///    matches the embedded signature — a situation that arises when
///    the outer `cargo test` (or a sibling scenario in the same lane)
///    has re-linked the binary between signing and scenario spawn.
/// 2. **Provenance sandbox**: `AppleSystemPolicy` refuses to apply
///    the provenance sandbox to a binary whose `com.apple.provenance`
///    extended attribute was lost or mangled — the classic case being
///    a `cp` of a cargo-built binary into a scenario-private staging
///    directory. The symptom is
///    `(AppleSystemPolicy) ASP: Unable to apply provenance sandbox`
///    in the system log and `SIGKILL (Code Signature Invalid)` to
///    the child, with empty stdout/stderr.
///
/// Both gates are repaired by stripping the extended attributes and
/// re-applying a fresh adhoc signature — `xattr -c <path>` followed by
/// `codesign --force --sign - <path>`. No-op on non-macOS platforms.
async fn ensure_binary_signatures_fresh(spec: &Spec, env_overrides: &[(String, String)]) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let _guard = codesign_refresh_lock().lock().await;
    for (key, value) in env_overrides {
        // Cover every binary the scenario could spawn: cargo-advertised
        // binaries via CARGO_BIN_EXE_* and scenario-local staged copies
        // via RKAT_TEST_BIN_*.
        if !key.starts_with("CARGO_BIN_EXE_") && !key.starts_with("RKAT_TEST_BIN_") {
            continue;
        }
        let path = Path::new(value);
        if !path.exists() {
            continue;
        }
        // Strip extended attributes first — `cp` on macOS carries
        // `com.apple.provenance` from the source, and the kernel's
        // AppleSystemPolicy rejects the exec when the provenance
        // sandbox can't be applied.
        let _ = tokio::process::Command::new("xattr")
            .arg("-c")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        // Now re-sign with a fresh adhoc signature so the signing
        // monitor accepts the current on-disk content.
        let output = tokio::process::Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await;
        match output {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                eprintln!(
                    "warning: codesign refresh failed for {} (lane scenario {}): {stderr}",
                    path.display(),
                    run_label(spec),
                );
            }
            Err(err) => {
                eprintln!(
                    "warning: failed to invoke codesign for {} (lane scenario {}): {err}",
                    path.display(),
                    run_label(spec),
                );
            }
        }
    }
}

fn codesign_refresh_lock() -> &'static AsyncMutex<()> {
    static LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| AsyncMutex::new(()))
}

fn workspace_root() -> PathBuf {
    if let Some(root) = std::env::var_os("WORKSPACE_ROOT") {
        return PathBuf::from(root);
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn repo_cargo() -> &'static Path {
    static REPO_CARGO: OnceLock<PathBuf> = OnceLock::new();
    REPO_CARGO
        .get_or_init(|| workspace_root().join("scripts").join("repo-cargo"))
        .as_path()
}

fn compatible_python_bin() -> Option<&'static str> {
    static PYTHON_BIN: OnceLock<Option<String>> = OnceLock::new();
    PYTHON_BIN
        .get_or_init(|| {
            for candidate in ["python3.11", "python3.10", "python3", "python"] {
                let output = std::process::Command::new(candidate)
                    .args([
                        "-c",
                        "import sys; print(f'{sys.version_info[0]}.{sys.version_info[1]}')",
                    ])
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .output();
                let Ok(output) = output else {
                    continue;
                };
                if !output.status.success() {
                    continue;
                }
                let version = String::from_utf8_lossy(&output.stdout);
                let mut parts = version.trim().split('.');
                let major = parts.next().and_then(|part| part.parse::<u32>().ok());
                let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
                if matches!((major, minor), (Some(major), Some(minor)) if (major, minor) >= (3, 10))
                {
                    return Some(candidate.to_string());
                }
            }
            None
        })
        .as_deref()
}

fn cargo_target_dir() -> Result<PathBuf, String> {
    if let Ok(value) = std::env::var("CARGO_TARGET_DIR") {
        return Ok(PathBuf::from(value));
    }

    static TARGET_DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    TARGET_DIR
        .get_or_init(|| {
            let output = std::process::Command::new(repo_cargo())
                .arg("--print-env")
                .output()
                .map_err(|error| format!("failed to query repo-cargo env: {error}"))?;
            if !output.status.success() {
                return Err(format!(
                    "repo-cargo --print-env failed: {}",
                    combine_output(&output.stdout, &output.stderr)
                ));
            }
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some(value) = line.strip_prefix("CARGO_TARGET_DIR=") {
                    return Ok(PathBuf::from(value));
                }
            }
            Err("repo-cargo --print-env did not report CARGO_TARGET_DIR".to_string())
        })
        .clone()
}

pub fn materialize_e2e_plan(
    selection: &E2eSelection,
    manifest_path: &Path,
) -> Result<E2ePlan, String> {
    if let Ok(bazel_bin_dir) = std::env::var("MEERKAT_E2E_BAZEL_BIN_DIR") {
        return materialize_bazel_plan(selection, manifest_path, Path::new(&bazel_bin_dir));
    }
    materialize_local_cargo_plan(selection, manifest_path)
}

pub fn materialize_local_cargo_plan(
    selection: &E2eSelection,
    manifest_path: &Path,
) -> Result<E2ePlan, String> {
    let plan = plan_for_selection(selection)?;
    let mut manifest = ArtifactManifest::default();

    for requirement in &plan.requirements {
        match requirement {
            ArtifactRequirement::RustBin(requirement) => {
                let path = materialize_rust_bin(requirement)?;
                manifest.rust_bins.insert(requirement.bin.clone(), path);
            }
            ArtifactRequirement::RustTest(requirement) => {
                let path = materialize_rust_test(requirement)?;
                manifest.rust_tests.insert(requirement.key(), path);
            }
            ArtifactRequirement::NodeBuild { cwd, setup } => materialize_node_build(cwd, *setup)?,
            ArtifactRequirement::PythonEnv { cwd } => materialize_python_env(cwd)?,
        }
    }

    if let Some(parent) = manifest_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create e2e artifact manifest directory {}: {error}",
                parent.display()
            )
        })?;
    }
    let json = serde_json::to_string_pretty(&manifest)
        .map_err(|error| format!("failed to serialize e2e artifact manifest: {error}"))?;
    std::fs::write(manifest_path, format!("{json}\n")).map_err(|error| {
        format!(
            "failed to write e2e artifact manifest {}: {error}",
            manifest_path.display()
        )
    })?;

    Ok(plan)
}

fn materialize_bazel_plan(
    selection: &E2eSelection,
    manifest_path: &Path,
    bazel_bin_dir: &Path,
) -> Result<E2ePlan, String> {
    let plan = plan_for_selection(selection)?;
    let mut manifest = ArtifactManifest::default();

    // Build provenance: with a stable warm output base, a path under
    // bazel-bin can hold a stale binary from an OLDER invocation (or from a
    // target the foundation selector never built), and an exists+executable
    // check cannot tell it from a fresh one. When the driving script records
    // the foundation build's Build Event Protocol stream
    // (`MEERKAT_E2E_BAZEL_BUILD_EVENTS`, written by
    // scripts/buildbuddy-bazel-poc and required by scripts/e2e-smoke-lane),
    // every bazel artifact served from this directory must be an output of
    // that invocation. The runfiles-based remote flow
    // (scripts/buildbuddy-e2e-smoke-remote-test) deliberately does not set
    // the variable: there the artifacts are declared inputs of the running
    // bazel test action, so bazel itself guarantees their freshness.
    let build_provenance = match std::env::var("MEERKAT_E2E_BAZEL_BUILD_EVENTS") {
        Ok(path) => Some(bazel_build_event_provenance(
            Path::new(&path),
            &workspace_root(),
            bazel_bin_dir,
        )?),
        Err(_) => None,
    };

    for requirement in &plan.requirements {
        match requirement {
            ArtifactRequirement::RustBin(requirement) => {
                let path =
                    bazel_rust_bin_path(bazel_bin_dir, build_provenance.as_ref(), requirement)?;
                manifest.rust_bins.insert(requirement.bin.clone(), path);
            }
            ArtifactRequirement::RustTest(requirement) => {
                let path =
                    bazel_rust_test_path(bazel_bin_dir, build_provenance.as_ref(), requirement)?;
                manifest.rust_tests.insert(requirement.key(), path);
            }
            ArtifactRequirement::NodeBuild { cwd, setup } => materialize_node_build(cwd, *setup)?,
            ArtifactRequirement::PythonEnv { cwd } => materialize_python_env(cwd)?,
        }
    }

    write_artifact_manifest(manifest_path, &manifest)?;
    Ok(plan)
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BazelBuildEventProvenance {
    invocation_id: String,
    bazel_bin_prefix: String,
    output_paths: BTreeSet<String>,
}

fn canonical_existing_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    std::fs::canonicalize(path)
        .map_err(|error| format!("failed to canonicalize {label} {}: {error}", path.display()))
}

/// Return the execroot-relative path of the exact configuration directory
/// materialized by this lane, for example
/// `bazel-out/darwin_arm64-fastbuild/bin`.
fn canonical_bazel_bin_prefix(bazel_bin_dir: &Path) -> Result<(PathBuf, String), String> {
    let canonical = canonical_existing_path(bazel_bin_dir, "Bazel bin directory")?;
    let components = canonical
        .components()
        .filter_map(|component| match component {
            std::path::Component::Normal(value) => value.to_str().map(str::to_owned),
            _ => None,
        })
        .collect::<Vec<_>>();
    let bazel_out = components
        .iter()
        .position(|component| component == "bazel-out")
        .ok_or_else(|| {
            format!(
                "Bazel bin directory {} is not under an execroot bazel-out configuration",
                canonical.display()
            )
        })?;
    let prefix = components[bazel_out..].join("/");
    if !prefix.ends_with("/bin") {
        return Err(format!(
            "Bazel bin directory {} does not end in a configuration bin directory",
            canonical.display()
        ));
    }
    Ok((canonical, prefix))
}

/// Parse and verify one complete foundation-build BEP stream.
///
/// A filename alone is not provenance: the same `pkg/target` may exist under
/// several Bazel configurations in one warm output base. This receipt binds
/// the outputs to the exact current `bazel-bin` configuration, the canonical
/// workspace, the current output base, a non-empty invocation id, the `build`
/// command, and a successful `buildFinished` terminal.
fn bazel_build_event_provenance(
    bep_path: &Path,
    expected_workspace: &Path,
    bazel_bin_dir: &Path,
) -> Result<BazelBuildEventProvenance, String> {
    let canonical_bep = canonical_existing_path(bep_path, "Bazel build-event provenance")?;
    let canonical_workspace = canonical_existing_path(expected_workspace, "workspace")?;
    let (canonical_bazel_bin, bazel_bin_prefix) = canonical_bazel_bin_prefix(bazel_bin_dir)?;
    let output_base = canonical_bazel_bin
        .ancestors()
        .find(|ancestor| ancestor.file_name().and_then(|name| name.to_str()) == Some("execroot"))
        .and_then(Path::parent)
        .ok_or_else(|| {
            format!(
                "Bazel bin directory {} is not inside an output-base execroot",
                canonical_bazel_bin.display()
            )
        })?;
    if !canonical_bep.starts_with(output_base) {
        return Err(format!(
            "Bazel build-event provenance {} is outside the current output base {}; \
             refusing a receipt from another lane",
            canonical_bep.display(),
            output_base.display()
        ));
    }

    let raw = std::fs::read_to_string(bep_path).map_err(|error| {
        format!(
            "failed to read Bazel build-event provenance {}: {error}",
            bep_path.display()
        )
    })?;
    let mut invocation_id = None;
    let mut invocation_workspace = None;
    let mut invocation_command = None;
    let mut overall_success = None;
    let mut output_paths = BTreeSet::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let event: serde_json::Value = serde_json::from_str(line).map_err(|error| {
            format!(
                "Bazel build-event provenance {} carries a non-JSON event line: {error}",
                bep_path.display()
            )
        })?;
        if let Some(started) = event.get("started") {
            if invocation_id.is_some() {
                return Err(format!(
                    "Bazel build-event provenance {} records more than one started event",
                    bep_path.display()
                ));
            }
            invocation_id = started
                .get("uuid")
                .and_then(serde_json::Value::as_str)
                .filter(|uuid| !uuid.is_empty())
                .map(str::to_owned);
            invocation_workspace = started
                .get("workspaceDirectory")
                .and_then(serde_json::Value::as_str)
                .map(PathBuf::from);
            invocation_command = started
                .get("command")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
        }
        if let Some(files) = event
            .get("namedSetOfFiles")
            .and_then(|set| set.get("files"))
            .and_then(serde_json::Value::as_array)
        {
            for file in files {
                let Some(name) = file.get("name").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Some(path_prefix) =
                    file.get("pathPrefix").and_then(serde_json::Value::as_array)
                else {
                    continue;
                };
                let Some(path_prefix) = path_prefix
                    .iter()
                    .map(serde_json::Value::as_str)
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                let mut full_path = path_prefix.join("/");
                if !full_path.is_empty() {
                    full_path.push('/');
                }
                full_path.push_str(name);
                output_paths.insert(full_path);
            }
        }
        if let Some(finished) = event.get("finished") {
            if overall_success.is_some() {
                return Err(format!(
                    "Bazel build-event provenance {} records more than one buildFinished event",
                    bep_path.display()
                ));
            }
            overall_success = finished
                .get("overallSuccess")
                .and_then(serde_json::Value::as_bool);
        }
    }

    let invocation_id = invocation_id.ok_or_else(|| {
        format!(
            "Bazel build-event provenance {} has no non-empty invocation id",
            bep_path.display()
        )
    })?;
    let invocation_workspace = invocation_workspace.ok_or_else(|| {
        format!(
            "Bazel build-event provenance {} does not bind a workspace directory",
            bep_path.display()
        )
    })?;
    let invocation_workspace =
        canonical_existing_path(&invocation_workspace, "BEP workspace directory")?;
    if invocation_workspace != canonical_workspace {
        return Err(format!(
            "Bazel build-event invocation {invocation_id} belongs to workspace {}, not current \
             workspace {}",
            invocation_workspace.display(),
            canonical_workspace.display()
        ));
    }
    if invocation_command.as_deref() != Some("build") {
        return Err(format!(
            "Bazel build-event invocation {invocation_id} records command {:?}, not the \
             e2e-smoke foundation build",
            invocation_command.as_deref()
        ));
    }
    if overall_success != Some(true) {
        return Err(format!(
            "Bazel build-event invocation {invocation_id} has no successful buildFinished \
             terminal; partial or failed foundation output is not provenance"
        ));
    }
    if output_paths.is_empty() {
        return Err(format!(
            "Bazel build-event invocation {invocation_id} records no configuration-bound output \
             paths; the foundation build did not produce trustworthy artifacts"
        ));
    }
    Ok(BazelBuildEventProvenance {
        invocation_id,
        bazel_bin_prefix,
        output_paths,
    })
}

/// Refuse an artifact path the recorded foundation invocation did not
/// produce: whatever file sits there is stale output from an earlier build.
fn require_built_by_recorded_invocation(
    provenance: Option<&BazelBuildEventProvenance>,
    relative: &str,
    label: &str,
) -> Result<(), String> {
    let Some(provenance) = provenance else {
        return Ok(());
    };
    let expected_output = format!("{}/{relative}", provenance.bazel_bin_prefix);
    if provenance.output_paths.contains(&expected_output) {
        return Ok(());
    }
    Err(format!(
        "Bazel e2e artifact for {label} ({expected_output}) is not an output of foundation \
         invocation {}; any file at that path is stale or belongs to another configuration. \
         Add the target to the e2e-smoke-rbe selector in scripts/buildbuddy-bazel-poc and \
         rebuild the foundation",
        provenance.invocation_id
    ))
}

fn write_artifact_manifest(
    manifest_path: &Path,
    manifest: &ArtifactManifest,
) -> Result<(), String> {
    if let Some(parent) = manifest_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create e2e artifact manifest directory {}: {error}",
                parent.display()
            )
        })?;
    }
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|error| format!("failed to serialize e2e artifact manifest: {error}"))?;
    std::fs::write(manifest_path, format!("{json}\n")).map_err(|error| {
        format!(
            "failed to write e2e artifact manifest {}: {error}",
            manifest_path.display()
        )
    })
}

fn bazel_rust_bin_relative(bin: &str) -> Option<&'static str> {
    match bin {
        "rkat" => Some("crates/meerkat-cli/rkat"),
        "rkat-mcp" => Some("crates/meerkat-mcp-server/rkat_mcp_bin"),
        "rkat-rest" => Some("crates/meerkat-rest/rkat_rest_bin"),
        "rkat-rpc" => Some("crates/meerkat-rpc/rkat_rpc_bin"),
        _ => None,
    }
}

fn bazel_rust_bin_path(
    bazel_bin_dir: &Path,
    build_provenance: Option<&BazelBuildEventProvenance>,
    requirement: &RustBinRequirement,
) -> Result<PathBuf, String> {
    let relative = bazel_rust_bin_relative(&requirement.bin).ok_or_else(|| {
        format!(
            "no Bazel e2e artifact mapping for Rust bin {} ({})",
            requirement.bin,
            requirement.key()
        )
    })?;
    require_built_by_recorded_invocation(build_provenance, relative, &requirement.key())?;
    require_executable_artifact(bazel_bin_dir.join(relative), &requirement.key())
}

fn bazel_rust_test_relative(key: &str) -> Result<&'static str, String> {
    match key {
        "meerkat-authorization:native_governed_loop" => {
            Ok("crates/meerkat-authorization/native_governed_loop_test")
        }
        "meerkat-integration-tests:smoke_shared_realm" => {
            Ok("tests/integration/smoke_shared_realm_test")
        }
        "meerkat-integration-tests:smoke_model_fallback" => {
            Ok("tests/integration/smoke_model_fallback_test")
        }
        "meerkat-integration-tests:smoke_mob_fork_off" => {
            Ok("tests/integration/smoke_mob_fork_off_test")
        }
        "meerkat-integration-tests:gpt_live_public_e2e" => {
            Ok("tests/integration/gpt_live_public_e2e_test")
        }
        "meerkat-comms:e2e" => Ok("crates/meerkat-comms/e2e_test"),
        "meerkat-mob:smoke_mob_flow_runtime" => {
            Ok("crates/meerkat-mob/smoke_mob_flow_runtime_test")
        }
        "meerkat-mob:smoke_mob_generated_image_comms" => {
            Ok("crates/meerkat-mob/smoke_mob_generated_image_comms_test")
        }
        "meerkat-mob:smoke_mob_idle_burn" => Ok("crates/meerkat-mob/smoke_mob_idle_burn_test"),
        "meerkat-mob:smoke_mob_turn_latency" => {
            Ok("crates/meerkat-mob/smoke_mob_turn_latency_test")
        }
        "meerkat-mob:smoke_mob_pictionary" => Ok("crates/meerkat-mob/smoke_mob_pictionary_test"),
        "meerkat-mob:smoke_mob_resume" => Ok("crates/meerkat-mob/smoke_mob_resume_test"),
        "meerkat:live_meerkat_regression" => Ok("crates/meerkat/live_meerkat_regression_test"),
        "meerkat:smoke_meerkat_sdk" => Ok("crates/meerkat/smoke_meerkat_sdk_test"),
        "meerkat-mcp-server:live_mcp_matrix" => {
            Ok("crates/meerkat-mcp-server/live_mcp_matrix_test")
        }
        "meerkat-rest:live_rest_matrix" => Ok("crates/meerkat-rest/live_rest_matrix_test"),
        "meerkat-rpc:live_smoke_rpc" => Ok("crates/meerkat-rpc/live_smoke_rpc_test"),
        "rkat:cli_mobpack_live_smoke" => Ok("crates/meerkat-cli/cli_mobpack_live_smoke_test"),
        "rkat:live_smoke_cli" => Ok("crates/meerkat-cli/live_smoke_cli_test"),
        "rkat:storage_migrate" => Ok("crates/meerkat-cli/storage_migrate_test"),
        "rkat:system_mob_host_daemon" => Ok("crates/meerkat-cli/system_mob_host_daemon_test"),
        other => Err(format!(
            "no Bazel e2e artifact mapping for Rust test {other}"
        )),
    }
}

fn bazel_rust_test_path(
    bazel_bin_dir: &Path,
    build_provenance: Option<&BazelBuildEventProvenance>,
    requirement: &RustTestRequirement,
) -> Result<PathBuf, String> {
    let key = requirement.key();
    let relative = bazel_rust_test_relative(&key)?;
    require_built_by_recorded_invocation(build_provenance, relative, &key)?;
    require_executable_artifact(bazel_bin_dir.join(relative), &key)
}

fn require_executable_artifact(path: PathBuf, label: &str) -> Result<PathBuf, String> {
    let metadata = std::fs::metadata(&path).map_err(|error| {
        format!(
            "missing Bazel e2e artifact for {label}: {} ({error})",
            path.display()
        )
    })?;
    if !metadata.is_file() {
        return Err(format!(
            "Bazel e2e artifact for {label} is not a file: {}",
            path.display()
        ));
    }
    Ok(path)
}

fn materialize_rust_bin(requirement: &RustBinRequirement) -> Result<PathBuf, String> {
    let mut args = vec![
        "build".to_string(),
        "-p".to_string(),
        requirement.package.clone(),
        "--bin".to_string(),
        requirement.bin.clone(),
    ];
    push_feature_args(&mut args, &requirement.features, requirement.all_features);
    args.push("--message-format=json".to_string());
    let messages = run_repo_cargo_json(&args)?;
    executable_from_cargo_messages(&messages, &requirement.bin, "bin")?.ok_or_else(|| {
        format!(
            "cargo did not report executable path for bin {} ({})",
            requirement.bin,
            requirement.key()
        )
    })
}

fn materialize_rust_test(requirement: &RustTestRequirement) -> Result<PathBuf, String> {
    let mut args = vec![
        "test".to_string(),
        "-p".to_string(),
        requirement.package.clone(),
        "--test".to_string(),
        requirement.test_target.clone(),
        "--no-run".to_string(),
    ];
    // A test build passes the package's test features, as the Cargo-mode
    // command does (PACKAGE_TEST_FEATURES).
    let mut features = requirement.features.clone();
    features.extend(
        package_test_features(&requirement.package)
            .iter()
            .map(|feature| (*feature).to_string()),
    );
    push_feature_args(&mut args, &features, requirement.all_features);
    args.push("--message-format=json".to_string());
    let messages = run_repo_cargo_json(&args)?;
    executable_from_cargo_messages(&messages, &requirement.test_target, "test")?.ok_or_else(|| {
        format!(
            "cargo did not report executable path for test {} ({})",
            requirement.test_target,
            requirement.key()
        )
    })
}

fn push_feature_args(args: &mut Vec<String>, features: &BTreeSet<String>, all_features: bool) {
    if all_features {
        args.push("--all-features".to_string());
    }
    if !features.is_empty() {
        args.push("--features".to_string());
        args.push(features.iter().cloned().collect::<Vec<_>>().join(","));
    }
}

fn run_repo_cargo_json(args: &[String]) -> Result<Vec<serde_json::Value>, String> {
    eprintln!("e2e materialize cargo: {}", args.join(" "));
    let output = StdCommand::new(repo_cargo())
        .args(args)
        .output()
        .map_err(|error| format!("failed to run repo-cargo {}: {error}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "repo-cargo {} failed (exit {:?}):\n{}",
            args.join(" "),
            output.status.code(),
            combine_output(&output.stdout, &output.stderr)
        ));
    }

    let mut messages = Vec::new();
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if line.trim().is_empty() {
            continue;
        }
        let value = serde_json::from_str(line)
            .map_err(|error| format!("failed to parse cargo JSON message '{line}': {error}"))?;
        messages.push(value);
    }
    Ok(messages)
}

fn materialize_node_build(cwd: &str, setup: NodeSetup) -> Result<(), String> {
    match cwd {
        "sdks/typescript" => {
            run_materialize_command(cwd, &["npm", "install", "--no-audit", "--no-fund"])?;
            run_materialize_command(cwd, &["npm", "run", "build"])?;
        }
        "tests/live_smoke/browser" => {
            run_materialize_command(cwd, &["/bin/sh", "-c", "test -d node_modules || npm ci"])?;
            // The GPT Live browser peer drives a bare page through Playwright;
            // only the browser raw-session and mobpack specs load the web SDK
            // and its WASM runtime, so only they pay for building it.
            if setup == NodeSetup::WebRuntime {
                run_materialize_command(
                    cwd,
                    &[
                        "/bin/sh",
                        "-c",
                        "test -d ../../../sdks/web/node_modules || npm --prefix ../../../sdks/web install",
                    ],
                )?;
                run_materialize_command_with_env(
                    cwd,
                    WEB_RUNTIME_BUILD_IF_STALE,
                    &[
                        ("CARGO_BUILD_JOBS", "1"),
                        ("MEERKAT_WEB_WASM_PROFILE", "dev"),
                    ],
                )?;
            }
            run_materialize_command(cwd, &["npx", "playwright", "install", "chromium"])?;
        }
        other => {
            return Err(format!(
                "no e2e materializer is defined for node build cwd '{other}'"
            ));
        }
    }
    Ok(())
}

fn materialize_python_env(cwd: &str) -> Result<(), String> {
    let python = compatible_python_bin().ok_or_else(|| {
        format!("cannot materialize python env for {cwd}: missing compatible python >=3.10")
    })?;
    let script = format!(
        "{python} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || {python} -m pip install -e \".[dev]\""
    );
    run_materialize_command(cwd, &["/bin/sh", "-c", script.as_str()])
}

fn run_materialize_command(cwd: &str, command: &[&str]) -> Result<(), String> {
    run_materialize_command_with_env(cwd, command, &[])
}

fn run_materialize_command_with_env(
    cwd: &str,
    command: &[&str],
    env: &[(&str, &str)],
) -> Result<(), String> {
    let Some((program, args)) = command.split_first() else {
        return Err(format!("empty e2e materialize command for {cwd}"));
    };
    eprintln!("e2e materialize setup ({cwd}): {}", command.join(" "));
    let started = std::time::Instant::now();
    let mut child = StdCommand::new(program);
    child.args(args).current_dir(workspace_root().join(cwd));
    for (key, value) in env {
        child.env(key, value);
    }
    let output = child.output().map_err(|error| {
        format!(
            "failed to run e2e materialize setup in {cwd}: {}: {error}",
            command.join(" ")
        )
    })?;
    eprintln!(
        "e2e materialize setup done ({cwd}) in {:.3}s: {}",
        started.elapsed().as_secs_f64(),
        command.join(" ")
    );
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "e2e materialize setup failed in {cwd} (exit {:?}): {}\n{}",
            output.status.code(),
            command.join(" "),
            combine_output(&output.stdout, &output.stderr)
        ))
    }
}

fn executable_from_cargo_messages(
    messages: &[serde_json::Value],
    target_name: &str,
    target_kind: &str,
) -> Result<Option<PathBuf>, String> {
    for message in messages {
        if message.get("reason").and_then(serde_json::Value::as_str) != Some("compiler-artifact") {
            continue;
        }
        let Some(target) = message.get("target") else {
            continue;
        };
        if target.get("name").and_then(serde_json::Value::as_str) != Some(target_name) {
            continue;
        }
        let has_kind = target
            .get("kind")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|kind| kind.as_str() == Some(target_kind)));
        if !has_kind {
            continue;
        }
        if let Some(executable) = message
            .get("executable")
            .and_then(serde_json::Value::as_str)
        {
            return Ok(Some(PathBuf::from(executable)));
        }
    }
    Ok(None)
}

pub fn strict_prereqs_enabled() -> bool {
    matches!(
        std::env::var("MEERKAT_STRICT_E2E_PREREQS").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}

fn strict_prereqs_for(spec: &Spec) -> bool {
    // These public-Live scenarios promise real provider audio. Selecting one
    // cannot become a successful readiness-only run when credentials or the
    // browser toolchain are missing.
    matches!(spec.id, Some(97..=107)) || strict_prereqs_enabled()
}

fn clean_e2e_scenario_targets_enabled() -> bool {
    matches!(
        std::env::var("MEERKAT_CLEAN_E2E_SCENARIO_TARGETS").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    )
}

fn completed_pre_commands() -> &'static Mutex<HashMap<String, PreCommandState>> {
    static PRE_COMMANDS: OnceLock<Mutex<HashMap<String, PreCommandState>>> = OnceLock::new();
    PRE_COMMANDS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn command_display(command: &[String]) -> String {
    normalize_command(command).join(" ")
}

fn command_display_with_env(command: &[String], env_overrides: &[(String, String)]) -> String {
    normalize_command_with_env_parts(command, env_overrides).join(" ")
}

fn scenario_spec(id: u16) -> Option<&'static Spec> {
    match id {
        15 => Some(&Spec {
            id: Some(15),
            lane: Lane::Live,
            title: "RPC full lifecycle and recall",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_15_full_rpc_conversation_flow",
                features: &[],
                all_features: false,
            },
        }),
        16 => Some(&Spec {
            id: Some(16),
            lane: Lane::Smoke,
            title: "RPC kitchen sink",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_16_kitchen_sink",
                features: &[],
                all_features: false,
            },
        }),
        17 => Some(&Spec {
            id: Some(17),
            lane: Lane::Live,
            title: "RPC multi-turn event streaming",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_17_multi_turn_event_streaming",
                features: &[],
                all_features: false,
            },
        }),
        18 => Some(&Spec {
            id: Some(18),
            lane: Lane::Live,
            title: "RPC config, capabilities, and errors",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_rpc_regression",
                test_name: "e2e_scenario_18_config_capabilities_errors",
                features: &[],
                all_features: false,
            },
        }),
        19 => Some(&Spec {
            id: Some(19),
            lane: Lane::Live,
            title: "RPC context injection recall",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_rpc_regression",
                test_name: "e2e_scenario_19_inject_context_recall",
                features: &[],
                all_features: false,
            },
        }),
        20 => Some(&Spec {
            id: Some(20),
            lane: Lane::Live,
            title: "RPC dedicated event stream roundtrip",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_rpc_regression",
                test_name: "e2e_scenario_20_streaming_events",
                features: &[],
                all_features: false,
            },
        }),
        21 => Some(&Spec {
            id: Some(21),
            lane: Lane::Smoke,
            title: "RPC mob deferred callback tools",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_21_mob_callback_tools",
                features: &[],
                all_features: false,
            },
        }),
        22 => Some(&Spec {
            id: Some(22),
            lane: Lane::Smoke,
            title: "RPC transport backpressure",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_22_transport_backpressure",
                features: &[],
                all_features: false,
            },
        }),
        23 => Some(&Spec {
            id: Some(23),
            lane: Lane::Smoke,
            title: "REST SSE follow-up event stream",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rest",
                test_target: "live_rest_matrix",
                test_name: "e2e_scenario_23_rest_sse_events_follow_continue_turn",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        24 => Some(&Spec {
            id: Some(24),
            lane: Lane::Live,
            title: "REST config, capabilities, health, and skills",
            timeout_secs: 600,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rest",
                test_target: "live_rest_matrix",
                test_name: "e2e_scenario_24_rest_config_capabilities_health_and_skills",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        25 => Some(&Spec {
            id: Some(25),
            lane: Lane::Smoke,
            title: "REST reload and resume on same realm root",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rest",
                test_target: "live_rest_matrix",
                test_name: "e2e_scenario_25_rest_reload_and_resume_on_same_realm_root",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        26 => Some(&Spec {
            id: Some(26),
            lane: Lane::Smoke,
            title: "CLI run and resume persistence",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_26_cli_run_resume_persistence",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        27 => Some(&Spec {
            id: Some(27),
            lane: Lane::Smoke,
            title: "CLI shell and structured output",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_27_cli_shell_and_structured_output",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        28 => Some(&Spec {
            id: Some(28),
            lane: Lane::Smoke,
            title: "CLI signed mobpack deploy",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_scenario_28_cli_mobpack_deploy_signed_strict_live",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        29 => Some(&Spec {
            id: Some(29),
            lane: Lane::Live,
            title: "CLI mob member turn probe",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_scenario_29_cli_mob_rpc_member_turn_probe",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        30 => Some(&Spec {
            id: Some(30),
            lane: Lane::Smoke,
            title: "CLI mob flow probe",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_scenario_30_cli_mob_rpc_flow_probe",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        31 => Some(&Spec {
            id: Some(31),
            lane: Lane::Smoke,
            title: "MCP stdio run and resume lifecycle",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-mcp"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-mcp-server",
                "--bin",
                "rkat-mcp",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_31_mcp_stdio_run_resume_lifecycle",
                features: &[],
                all_features: false,
            },
        }),
        88 => Some(&Spec {
            id: Some(88),
            lane: Lane::Smoke,
            title: "CLI adaptive mobpack finish decision",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_smoke_s88_adaptive_mobpack",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        89 => Some(&Spec {
            id: Some(89),
            lane: Lane::Smoke,
            title: "CLI mobpack callable flow run",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_smoke_mobpack_callable_flow_run_live",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        90 => Some(&Spec {
            id: Some(90),
            lane: Lane::Smoke,
            title: "OpenAI Responses tool-result image output",
            timeout_secs: 300,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat",
                test_target: "live_meerkat_regression",
                test_name: "e2e_smoke_openai_responses_tool_result_image_output",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        32 => Some(&Spec {
            id: Some(32),
            lane: Lane::Live,
            title: "MCP stdio config, capabilities, and skills",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-mcp"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-mcp-server",
                "--bin",
                "rkat-mcp",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_32_mcp_stdio_config_capabilities_and_skills",
                features: &[],
                all_features: false,
            },
        }),
        33 => Some(&Spec {
            id: Some(33),
            lane: Lane::Live,
            title: "MCP stdio event stream roundtrip",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-mcp"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-mcp-server",
                "--bin",
                "rkat-mcp",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_33_mcp_stdio_event_stream_read_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        34 => Some(&Spec {
            id: Some(34),
            lane: Lane::Live,
            title: "MCP streamable HTTP run and resume lifecycle",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_34_mcp_streamable_http_run_resume_lifecycle",
                features: &[],
                all_features: false,
            },
        }),
        35 => Some(&Spec {
            id: Some(35),
            lane: Lane::Live,
            title: "MCP streamable HTTP config, capabilities, and skills",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_35_mcp_streamable_http_config_capabilities_and_skills",
                features: &[],
                all_features: false,
            },
        }),
        36 => Some(&Spec {
            id: Some(36),
            lane: Lane::Live,
            title: "MCP streamable HTTP event stream and archive",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "live_mcp_matrix",
                test_name: "e2e_scenario_36_mcp_streamable_http_event_stream_and_archive_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        37 => Some(&Spec {
            id: Some(37),
            lane: Lane::Live,
            title: "Python SDK full lifecycle and capabilities",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["python3", "cargo"],
            cwd: "sdks/python",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "/bin/sh",
                    "-c",
                    "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
            ],
            command: CommandSpec::Pytest {
                test_file: "tests/test_e2e_smoke.py",
                test_name: "test_smoke_scenario_37_full_lifecycle_and_capabilities",
            },
        }),
        38 => Some(&Spec {
            id: Some(38),
            lane: Lane::Smoke,
            title: "Python SDK context injection and streaming",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["python3", "cargo"],
            cwd: "sdks/python",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "/bin/sh",
                    "-c",
                    "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
            ],
            command: CommandSpec::Pytest {
                test_file: "tests/test_e2e_smoke.py",
                test_name: "test_smoke_scenario_38_inject_context_and_streaming",
            },
        }),
        39 => Some(&Spec {
            id: Some(39),
            lane: Lane::Smoke,
            title: "Python SDK persistent reconnect and runtime accept",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["python3", "cargo"],
            cwd: "sdks/python",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "/bin/sh",
                    "-c",
                    "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
            ],
            command: CommandSpec::Pytest {
                test_file: "tests/test_e2e_smoke.py",
                test_name: "test_smoke_scenario_39_persistent_reconnect_and_turn_start",
            },
        }),
        40 => Some(&Spec {
            id: Some(40),
            lane: Lane::Smoke,
            title: "Python SDK mixed-provider swarm probe",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["python3", "cargo"],
            cwd: "sdks/python",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "/bin/sh",
                    "-c",
                    "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
            ],
            command: CommandSpec::Pytest {
                test_file: "tests/test_e2e_smoke.py",
                test_name: "test_smoke_scenario_40_mixed_provider_swarm_probe",
            },
        }),
        41 => Some(&Spec {
            id: Some(41),
            lane: Lane::Live,
            title: "TypeScript SDK full lifecycle and recall",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 41",
            },
        }),
        42 => Some(&Spec {
            id: Some(42),
            lane: Lane::Live,
            title: "TypeScript SDK deferred context and streaming",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 42",
            },
        }),
        43 => Some(&Spec {
            id: Some(43),
            lane: Lane::Smoke,
            title: "TypeScript SDK persistent reconnect and resume",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 43",
            },
        }),
        44 => Some(&Spec {
            id: Some(44),
            lane: Lane::Smoke,
            title: "TypeScript SDK mixed-provider swarm probe",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 44",
            },
        }),
        45 => Some(&Spec {
            id: Some(45),
            lane: Lane::Live,
            title: "Browser raw session lifecycle",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &[
                    "/bin/sh",
                    "-c",
                    "test -d ../../../sdks/web/node_modules || npm --prefix ../../../sdks/web install",
                ],
                WEB_RUNTIME_BUILD_IF_STALE,
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::Raw {
                argv: &[
                    "npm",
                    "run",
                    "smoke",
                    "--",
                    "--scenario",
                    "BROWSER-RAW-SESSION-001",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        46 => Some(&Spec {
            id: Some(46),
            lane: Lane::Live,
            title: "Browser raw session recall",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &[
                    "/bin/sh",
                    "-c",
                    "test -d ../../../sdks/web/node_modules || npm --prefix ../../../sdks/web install",
                ],
                WEB_RUNTIME_BUILD_IF_STALE,
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::Raw {
                argv: &[
                    "npm",
                    "run",
                    "smoke",
                    "--",
                    "--scenario",
                    "BROWSER-RAW-RECALL-002",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        47 => Some(&Spec {
            id: Some(47),
            lane: Lane::Smoke,
            title: "Browser mobpack session flow",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &[
                    "/bin/sh",
                    "-c",
                    "test -d ../../../sdks/web/node_modules || npm --prefix ../../../sdks/web install",
                ],
                WEB_RUNTIME_BUILD_IF_STALE,
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::Raw {
                argv: &[
                    "npm",
                    "run",
                    "smoke",
                    "--",
                    "--scenario",
                    "BROWSER-MOBPACK-SESSION-003",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        48 => Some(&Spec {
            id: Some(48),
            lane: Lane::Smoke,
            title: "Browser raw mob lifecycle",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &[
                    "/bin/sh",
                    "-c",
                    "test -d ../../../sdks/web/node_modules || npm --prefix ../../../sdks/web install",
                ],
                WEB_RUNTIME_BUILD_IF_STALE,
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::Raw {
                argv: &[
                    "npm",
                    "run",
                    "smoke",
                    "--",
                    "--scenario",
                    "BROWSER-RAW-MOB-004",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        49 => Some(&Spec {
            id: Some(49),
            lane: Lane::Smoke,
            title: "Cross-surface RPC to REST shared-realm roundtrip",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_49_rpc_rest_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        50 => Some(&Spec {
            id: Some(50),
            lane: Lane::Smoke,
            title: "Cross-surface REST to CLI shared-realm roundtrip",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_50_rest_cli_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        51 => Some(&Spec {
            id: Some(51),
            lane: Lane::Smoke,
            title: "Cross-surface RPC to MCP shared-realm parity",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_51_rpc_mcp_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        52 => Some(&Spec {
            id: Some(52),
            lane: Lane::Smoke,
            title: "Cross-surface CLI to RPC to CLI continuity",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_52_cli_rpc_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        53 => Some(&Spec {
            id: Some(53),
            lane: Lane::Smoke,
            title: "Cross-surface CLI to REST to CLI continuity",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_53_cli_rest_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        54 => Some(&Spec {
            id: Some(54),
            lane: Lane::Smoke,
            title: "Cross-surface shared-realm mob visibility",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/scenario-54/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/scenario-54/rkat-rpc",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["mkdir", "-p", "{cargo_target_dir}/e2e-bins/scenario-54"],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/scenario-54/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/scenario-54/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_54_shared_realm_mob_sessions_visible_to_cli",
                features: &[],
                all_features: false,
            },
        }),
        55 => Some(&Spec {
            id: Some(55),
            lane: Lane::Smoke,
            title: "RPC+REST callback peer storm resume",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat-rpc",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_REST",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat-rest",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rest",
                    "--bin",
                    "rkat-rest",
                    "--features",
                    "mob",
                ],
                &["mkdir", "-p", "{cargo_target_dir}/e2e-bins/scenario-55"],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat-rpc",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rest",
                    "{cargo_target_dir}/e2e-bins/scenario-55/rkat-rest",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_55_rpc_rest_callback_peer_storm_resume",
                features: &[],
                all_features: false,
            },
        }),
        56 => Some(&Spec {
            id: Some(56),
            lane: Lane::System,
            title: "RPC+REST explicit mob registry restores",
            timeout_secs: 300,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/scenario-56/rkat-rpc",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_REST",
                    "{cargo_target_dir}/e2e-bins/scenario-56/rkat-rest",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rest",
                    "--bin",
                    "rkat-rest",
                    "--features",
                    "mob",
                ],
                &["mkdir", "-p", "{cargo_target_dir}/e2e-bins/scenario-56"],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/scenario-56/rkat-rpc",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rest",
                    "{cargo_target_dir}/e2e-bins/scenario-56/rkat-rest",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "rpc_rest_explicit_mob_registry_restores_without_live_api",
                features: &[],
                all_features: false,
            },
        }),
        71 => Some(&Spec {
            id: Some(71),
            lane: Lane::Smoke,
            title: "Live adapter realtime audio roundtrip with TTS barge-in and recall",
            timeout_secs: 600,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-rpc"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-rpc",
                "--features",
                "comms,mcp,schedule,workgraph,mob",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_71_live_adapter_channel_lifecycle_rpc_ws",
                features: &[],
                all_features: false,
            },
        }),
        72 => Some(&Spec {
            id: Some(72),
            lane: Lane::Smoke,
            title: "Live adapter model-switch continuity with TTS audio",
            timeout_secs: 600,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-rpc"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-rpc",
                "--features",
                "comms,mcp,schedule,workgraph,mob",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_72_live_adapter_model_switch_continuity",
                features: &[],
                all_features: false,
            },
        }),
        91 => Some(&Spec {
            id: Some(91),
            lane: Lane::Smoke,
            title: "Live image canonical persistence and reconnect continuity",
            timeout_secs: 600,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-rpc"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "meerkat-rpc",
                "--features",
                "comms,mcp,schedule,workgraph,mob",
            ]],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_91_live_adapter_image_input_dominant_color",
                features: &[],
                all_features: false,
            },
        }),
        92 => Some(&Spec {
            id: Some(92),
            lane: Lane::Smoke,
            title: "Real provider-backed placed remote mob roundtrip",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_flow_runtime",
                test_name: "e2e_smoke_s92_remote_mob_live_placed_overlay_roundtrip",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        93 => Some(&Spec {
            id: Some(93),
            lane: Lane::Smoke,
            title: "Two-host live remote mob parallel branches and join",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_flow_runtime",
                test_name: "e2e_smoke_s93_remote_mob_two_host_constellation_join",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        94 => Some(&Spec {
            id: Some(94),
            lane: Lane::Smoke,
            title: "CLI shorthand prompt default command",
            timeout_secs: 600,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat"],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_94_cli_shorthand_prompt",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        95 => Some(&Spec {
            id: Some(95),
            lane: Lane::Smoke,
            title: "CLI slow-MCP resume journey",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat"],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_95_cli_slow_mcp_resume_journey",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        96 => Some(&Spec {
            id: Some(96),
            lane: Lane::Smoke,
            title: "Mob fork_off live vertical: durable fork inherits transcript and provider cache",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_mob_fork_off",
                test_name: "e2e_smoke_s96_mob_fork_off_vertical",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        97 => Some(&Spec {
            id: Some(97),
            lane: Lane::Smoke,
            title: "GPT Live public client-context production delegation vertical",
            timeout_secs: 1200,
            // The public Live API is reached with a plain OpenAI API key; the
            // realm binding sources it from the environment.
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            // This vertical composes the full RPC, Mob, live-machine, and
            // provider authority graph in one libtest thread; the default
            // 16 MiB test stack is insufficient for that composition.
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_97_gpt_live_public_client_context_vertical",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        98 => Some(&Spec {
            id: Some(98),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio shared-host close/reopen and existing-member execution",
            timeout_secs: 1200,
            // The public Live API is reached with a plain OpenAI API key; the
            // realm binding sources it from the environment.
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            // Same composition and stack budget as scenario 97.
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_98_gpt_live_public_playback_settlement_and_reopen",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        99 => Some(&Spec {
            id: Some(99),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio concurrent historical context bootstrap",
            timeout_secs: 1500,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_99_gpt_live_public_concurrent_context",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        100 => Some(&Spec {
            id: Some(100),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio morning standup (timed multi-turn, delegation, barge-in, close)",
            timeout_secs: 1200,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_100_gpt_live_public_morning_standup",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        101 => Some(&Spec {
            id: Some(101),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio busy backend (slow job, quick question, second slow job in parallel)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_101_gpt_live_public_busy_backend",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        102 => Some(&Spec {
            id: Some(102),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio who are you (capabilities, roster preface, ask another member)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_102_gpt_live_public_who_are_you",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        103 => Some(&Spec {
            id: Some(103),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio interrupt and recover (long monologue with pauses, barge-in, corrections)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_103_gpt_live_public_interrupt_and_recover",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        104 => Some(&Spec {
            id: Some(104),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio handoff voice to typed to voice (close mid-job, typed turn, reopen)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_104_gpt_live_public_handoff_voice_typed_voice",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        105 => Some(&Spec {
            id: Some(105),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio fork and merge, parallel variant (DurableFork, artifact doubling, typed correction)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_105_gpt_live_public_fork_and_merge_parallel",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        106 => Some(&Spec {
            id: Some(106),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio long haul (ten exchanges, holds, two reopen cycles with summary)",
            timeout_secs: 1800,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_106_gpt_live_public_long_haul",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        107 => Some(&Spec {
            id: Some(107),
            lane: Lane::Smoke,
            title: "GPT Live public real-audio stuck close convergence (transport cut mid-job, host close, reopen)",
            timeout_secs: 900,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo", "node", "npm"],
            cwd: "tests/live_smoke/browser",
            env: &[("RUST_MIN_STACK", "67108864")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"],
                &["npx", "playwright", "install", "chromium"],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "gpt_live_public_e2e",
                test_name: "e2e_scenario_107_gpt_live_public_stuck_close_convergence",
                features: &["openai-live-e2e"],
                all_features: false,
            },
        }),
        73 => Some(&Spec {
            id: Some(73),
            lane: Lane::Smoke,
            title: "CLI generate_image blob save",
            // The timed command compiles the live_smoke_cli test target in the
            // per-lane target dir (cold, competing with the parallel lane
            // storm) before the live run; the live phase alone measures ~400s
            // (hosted OpenAI image generation + web search), with the inner
            // rkat command capped at 600s. 900s was structurally too small for
            // cold-compile + live; match the sibling image-generation lanes
            // (s74/s77+) at 1800s.
            timeout_secs: 1800,
            required_env: &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat"],
            pre_commands: &[&[
                "cargo",
                "build",
                "-p",
                "rkat",
                "--features",
                "session-store,openai,gemini,skills,comms,mcp,schedule,workgraph,mob",
            ]],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_73_cli_generate_image_openai_default",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        74 => Some(&Spec {
            id: Some(74),
            lane: Lane::Smoke,
            title: "Python SDK generate_image Gemini provider params",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["python3", "cargo"],
            cwd: "sdks/python",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "/bin/sh",
                    "-c",
                    "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest, pytest_asyncio' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
                ],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
            ],
            command: CommandSpec::Pytest {
                test_file: "tests/test_e2e_smoke.py",
                test_name: "test_smoke_scenario_74_python_sdk_gemini_image_provider_params",
            },
        }),
        75 => Some(&Spec {
            id: Some(75),
            lane: Lane::Smoke,
            title: "TypeScript SDK generate_image OpenAI provider params",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 75",
            },
        }),
        76 => Some(&Spec {
            id: Some(76),
            lane: Lane::Smoke,
            title: "TypeScript SDK cross-provider image model-switch stress",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 76",
            },
        }),
        77 => Some(&Spec {
            id: Some(77),
            lane: Lane::Smoke,
            title: "TypeScript SDK stacked image generate/edit turn",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 77",
            },
        }),
        78 => Some(&Spec {
            id: Some(78),
            lane: Lane::Smoke,
            title: "TypeScript SDK cross-provider image relay readback",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 78",
            },
        }),
        79 => Some(&Spec {
            id: Some(79),
            lane: Lane::Smoke,
            title: "TypeScript SDK mob image critic handoff",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 79",
            },
        }),
        80 => Some(&Spec {
            id: Some(80),
            lane: Lane::Smoke,
            title: "TypeScript SDK persisted generated image resume",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 80",
            },
        }),
        81 => Some(&Spec {
            id: Some(81),
            lane: Lane::Smoke,
            title: "TypeScript SDK parallel image storm",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 81",
            },
        }),
        82 => Some(&Spec {
            id: Some(82),
            lane: Lane::Smoke,
            title: "TypeScript SDK blob image roundtrip",
            timeout_secs: 2400,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
            ],
            required_bins: &["node", "npm", "cargo"],
            cwd: "sdks/typescript",
            env: &[("MEERKAT_BIN_PATH", "{cargo_target_dir}/debug/rkat-rpc")],
            cargo_bin_env: &[],
            pre_commands: &[
                &["npm", "install", "--no-audit", "--no-fund"],
                &[
                    "cargo",
                    "build",
                    "-p",
                    "meerkat-rpc",
                    "--bin",
                    "rkat-rpc",
                    "--features",
                    "mob",
                ],
                &["npm", "run", "build"],
            ],
            command: CommandSpec::NodeTest {
                test_file: "tests/e2e_smoke.test.mjs",
                test_name: "Scenario 82",
            },
        }),
        83 => Some(&Spec {
            id: Some(83),
            lane: Lane::Smoke,
            title: "Comms multimodal MCP roundtrip",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-comms",
                test_target: "e2e",
                test_name: "e2e_smoke_mcp_multimodal_blob_response_transport",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        84 => Some(&Spec {
            id: Some(84),
            lane: Lane::Smoke,
            title: "Mob generated-image comms roundtrip",
            timeout_secs: 900,
            required_env: &[
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_generated_image_comms",
                test_name: "e2e_smoke_mob_generated_image_comms_blob_request_response",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        85 => Some(&Spec {
            id: Some(85),
            lane: Lane::Smoke,
            title: "WorkGraph downstream agent spine",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/scenario-85/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/scenario-85/rkat-rpc",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &["mkdir", "-p", "{cargo_target_dir}/e2e-bins/scenario-85"],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/scenario-85/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/scenario-85/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_scenario_85_workgraph_downstream_agent_spine",
                features: &[],
                all_features: false,
            },
        }),
        86 => Some(&Spec {
            id: Some(86),
            lane: Lane::Smoke,
            title: "Mob provider image relay readout",
            timeout_secs: 900,
            required_env: &[
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
                &["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_generated_image_comms",
                test_name: "e2e_smoke_s86_mob_provider_image_relay_readout",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        87 => Some(&Spec {
            id: Some(87),
            lane: Lane::Smoke,
            title: "RPC transcript rewrite revision graph",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_87_transcript_rewrite_revision_graph",
                features: &[],
                all_features: false,
            },
        }),
        _ => None,
    }
}

fn suite_spec(name: &str) -> Option<&'static Spec> {
    match name {
        "adr-infrastructure-policy-control" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "E1: native policy refusal preserves same-batch permitted sibling",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "meerkat-authorization",
                    "--test",
                    "native_governed_loop",
                    "e1_policy_control::adr_e1_policy_control_same_batch_native_run",
                    "--",
                    "--exact",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "fixture-embedded-min" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: embedded fixture roundtrip",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "{repo_root}/scripts/repo-cargo",
                    "run",
                    "-p",
                    "surface-build-fixtures",
                    "--bin",
                    "embedded_min",
                    "--",
                    "basic-roundtrip",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "fixture-runtime-backed-min" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: runtime-backed fixture roundtrip",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "{repo_root}/scripts/repo-cargo",
                    "run",
                    "-p",
                    "surface-build-fixtures",
                    "--bin",
                    "runtime_backed_min",
                    "--",
                    "basic-roundtrip",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-deterministic" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: rkat deterministic run/resume",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "{repo_root}/scripts/repo-cargo",
                    "test",
                    "-p",
                    "rkat",
                    "--features",
                    "integration-real-tests",
                    "--test",
                    "system_cli_resume",
                    "integration_real_cli_resume_tools",
                    "--",
                    "--ignored",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-rpc-deterministic" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: rkat-rpc built-binary deterministic roundtrip",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "tcp_e2e",
                test_name: "tcp_e2e_session_create_and_turn_start_with_test_client",
                features: &[],
                all_features: false,
            },
        }),
        "surface-rkat-rest-deterministic" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: rkat-rest built-binary deterministic roundtrip",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rest",
                test_target: "binary_http_e2e",
                test_name: "http_e2e_create_and_continue_with_test_client",
                features: &[],
                all_features: false,
            },
        }),
        "surface-rkat-mcp-deterministic" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: rkat-mcp built-binary deterministic run/resume",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "binary_stdio_e2e",
                test_name: "stdio_e2e_run_and_resume",
                features: &[],
                all_features: false,
            },
        }),
        "surface-rkat-mcp-workgraph-evidence" => Some(&Spec {
            id: None,
            lane: Lane::Build,
            title: "Build lane: rkat-mcp evidence paging over stdio",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[("RKAT_TEST_CLIENT", "1")],
            cargo_bin_env: &["rkat-mcp"],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mcp-server",
                test_target: "binary_stdio_e2e",
                test_name: "stdio_workgraph_evidence_cursor_walk_and_stale_revision",
                features: &[],
                all_features: false,
            },
        }),
        "cli-init-snapshot" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI init snapshot",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_init",
                test_name: "integration_real_rkat_init_snapshot",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-mob-host-daemon" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "rkat mob host daemon lifecycle (multi-host §W4.5)",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_mob_host_daemon",
                test_name: "integration_real_mob_host_daemon_lifecycle",
                features: &["integration-real-tests", "mob", "comms"],
                all_features: false,
            },
        }),
        "cli-mob-verbs" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "rkat mob console verbs over real TCP (multi-host §17.11, T-B14)",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_mob_cli_verbs",
                test_name: "integration_real_mob_cli_verbs_over_tcp",
                features: &["integration-real-tests", "mob", "comms"],
                all_features: false,
            },
        }),
        "cli-mob-run-custody" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "rkat mob run custody: SIGTERM convergence + detach custody-lost cause",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT",
                "{cargo_target_dir}/e2e-bins/system-mob-run-custody/rkat",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &[
                    "cargo",
                    "build",
                    "-p",
                    "rkat",
                    "--bin",
                    "rkat",
                    "--features",
                    "integration-real-tests,mob",
                ],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-mob-run-custody",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/system-mob-run-custody/rkat",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_mob_run_custody",
                test_name: "integration_real_mob_run_",
                features: &["integration-real-tests", "mob"],
                all_features: false,
            },
        }),
        "cli-resume-tools" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI resume tools",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_resume",
                test_name: "integration_real_cli_resume_tools",
                // yolo's Full preset enables `memory` only when the build
                // supports it (`cfg!(feature = "memory-store-session")`), so the
                // scenario must build rkat with memory or the
                // `memory should be recorded for yolo` assertion degrades to
                // Disable and fails.
                features: &["integration-real-tests", "memory-store-session"],
                all_features: false,
            },
        }),
        "cli-export-atif" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI ATIF trajectory export",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_export_atif",
                test_name: "integration_real_cli_export_atif",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-mcp-pending-resume" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI resume journey across a pending-MCP committed boundary",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_mcp_pending",
                test_name: "integration_real_cli_mcp_pending_resume_journey",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-servers" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI sessions use the selected realm's own MCP servers",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_servers",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-access-ceiling" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI realm MCP access ceilings hold in fresh processes",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_access_ceiling",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-ceiling-invocation" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI realm MCP ceiling refuses an unoffered call at invocation",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_ceiling_refuses_invocation",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-installation-per-agent" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI governed realm MCP installation is offered only to the granted agent",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_installation_does_not_grant_every_agent",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-original-session-restart" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI original session gains, keeps and loses a realm MCP connection across restarts",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_original_session_across_restart",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-per-agent-grant" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI governed realm MCP installation reaches only the granted agent",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_installation_does_not_grant_every_agent",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "rpc-mcp-original-session-attachment" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC sign-in attaches an MCP connection to the original session only",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "realm_mcp_original_session",
                test_name: "integration_real_rpc_mcp_original_session_attachment",
                features: &[],
                all_features: false,
            },
        }),
        "cli-realm-mcp-missing-tool-call-local" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI model call to a missing tool is call-local feedback and the turn continues",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_refused_write_is_call_local_feedback",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-realm-mcp-review-rule" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI governed realm refuses an operation a review rule puts above R1",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "system_cli_realm_mcp",
                test_name: "integration_real_cli_realm_mcp_review_rule_refuses_above_r1",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "rpc-mcp-other-realm-no-credential" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC another realm gets no MCP credential of the first realm",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "realm_mcp_original_session",
                test_name: "integration_real_rpc_mcp_other_realm_gets_no_credential",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-mcp-sign-out-unpublishes" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC sign-out unpublishes an MCP connection and sign-in restores it",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "realm_mcp_original_session",
                test_name: "integration_real_rpc_mcp_sign_out_revokes_original_session",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-job-end-wakes-starting-agent" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: an agent's own background job end wakes it into a turn with the record",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/system-rpc-job-end-wake/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-rpc-job-end-wake",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-rpc-job-end-wake/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "job_end_wakes_starter_process",
                test_name: "integration_real_rpc_an_agents_background_job_end_wakes_it_into_a_turn_that_carries_the_result",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-host-started-job-end-starts-no-run" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a job the host started starts no run when it ends",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/system-rpc-host-job-end/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-rpc-host-job-end",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-rpc-host-job-end/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "job_end_wakes_starter_process",
                test_name: "integration_real_rpc_a_job_the_host_started_starts_no_run_when_it_ends",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-host-monitor-end-leaves-own-job-end-its-turn" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a host monitor's end leaves the agent's own job end its turn (record, notification, event)",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/system-rpc-host-monitor-then-own-job/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-rpc-host-monitor-then-own-job",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-rpc-host-monitor-then-own-job/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "job_end_wakes_starter_process",
                // The three deliveries: one row each, selected by this prefix.
                test_name: "integration_real_rpc_a_host_monitor_end_leaves_the_agents_own_job_end_its_turn",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-client-turn-leaves-own-job-end-its-turn" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a client turn leaves the agent's own job end its turn",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/system-rpc-client-turn-then-own-job/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-rpc-client-turn-then-own-job",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-rpc-client-turn-then-own-job/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "job_end_wakes_starter_process",
                test_name: "integration_real_rpc_a_client_turn_leaves_the_agents_own_job_end_its_turn",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-survivor-serves" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a release lets a survivor of a retired seating member serve on its session",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_release_lets_a_survivor_of_a_retired_seating_member_serve_on_its_session",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-then-host-restart" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a released survivor, then a kill and restart of the host",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_released_survivor_and_then_a_kill_and_restart_of_the_host",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-after-host-restart" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a kill and restart of the host between the retire and the release",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_kill_and_restart_of_the_host_between_the_retire_and_the_release",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-work-in-flight" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a release with the survivor's work in flight is refused and strands nothing",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_release_with_the_survivors_work_in_flight_is_refused_and_strands_nothing",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-chain" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: the host releases a survivor and then the member the survivor seated",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_the_host_releases_a_survivor_and_then_the_member_the_survivor_seated",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-seating-released" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a release of the seating member strands the survivor until its own release",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_release_of_the_seating_member_strands_the_survivor_until_its_own_release",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-chain-nobody-retired" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: releases down a chain and a restart leave each member on its session",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_releases_down_a_chain_and_a_restart_leave_each_member_on_its_session",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-waited-dispatch-over-retire" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a waited dispatch reaches its caller over the seating member's retire",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_waited_dispatch_reaches_its_caller_over_the_seating_members_retire",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-waited-dispatch-over-release" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: a waited dispatch reaches its caller over the release of its target's seater",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_a_waited_dispatch_reaches_its_caller_over_the_release_of_its_targets_seater",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-member-release-no-agent-tool" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "RPC process: no agent tool surface offers the member release",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "mob_release_member_process",
                test_name: "integration_real_rpc_no_agent_tool_surface_offers_the_release",
                features: &[],
                all_features: false,
            },
        }),
        "rest-resume-metadata" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "REST resume metadata",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rest",
                test_target: "system_rest_resume",
                test_name: "integration_real_rest_resume_metadata",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-capabilities-and-config" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI capabilities and config",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_scenario_28_cli_capabilities_and_config",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-mobpack-pack-inspect-validate" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI mobpack pack/inspect/validate",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_smoke_mobpack_pack_inspect_validate",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-wasm-surface-gate" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI wasm surface gate",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_smoke_wasm_surface_gate",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-wasm-forbidden-capability" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "CLI wasm forbidden capability rejection",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_smoke_wasm_forbidden_capability_rejected",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-mob-rpc-state-machine-probe" => Some(&Spec {
            id: None,
            lane: Lane::Live,
            title: "CLI mob RPC state machine probe",
            timeout_secs: 600,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "cli_mobpack_live_smoke",
                test_name: "e2e_cli_mob_rpc_state_machine_probe",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "sqlite-shared-realm-rpc-rest-rpc" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "SQLite shared realm RPC -> REST -> RPC",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/system-rpc-rest-rpc/rkat-rpc",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_REST",
                    "{cargo_target_dir}/e2e-bins/system-rpc-rest-rpc/rkat-rest",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &["cargo", "build", "-p", "meerkat-rest", "--bin", "rkat-rest"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-rpc-rest-rpc",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-rpc-rest-rpc/rkat-rpc",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rest",
                    "{cargo_target_dir}/e2e-bins/system-rpc-rest-rpc/rkat-rest",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "system_shared_realm",
                test_name: "rpc_rest_rpc_default_sqlite_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        "sqlite-shared-realm-cli-rpc-cli" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "SQLite shared realm CLI -> RPC -> CLI",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/system-cli-rpc-cli/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/system-cli-rpc-cli/rkat-rpc",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-cli-rpc-cli",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/system-cli-rpc-cli/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-cli-rpc-cli/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "system_shared_realm",
                test_name: "cli_rpc_cli_default_sqlite_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        "sqlite-shared-realm-cli-rest-cli" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "SQLite shared realm CLI -> REST -> CLI",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/system-cli-rest-cli/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_REST",
                    "{cargo_target_dir}/e2e-bins/system-cli-rest-cli/rkat-rest",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &["cargo", "build", "-p", "meerkat-rest", "--bin", "rkat-rest"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-cli-rest-cli",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/system-cli-rest-cli/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rest",
                    "{cargo_target_dir}/e2e-bins/system-cli-rest-cli/rkat-rest",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "system_shared_realm",
                test_name: "cli_rest_cli_default_sqlite_shared_realm_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        "workgraph-shared-realm-observability" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "WorkGraph shared-realm observability across CLI/RPC/REST",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                (
                    "RKAT_TEST_BIN_RKAT",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_RPC",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat-rpc",
                ),
                (
                    "RKAT_TEST_BIN_RKAT_REST",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat-rest",
                ),
            ],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "rkat", "--bin", "rkat"],
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &["cargo", "build", "-p", "meerkat-rest", "--bin", "rkat-rest"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat-rpc",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rest",
                    "{cargo_target_dir}/e2e-bins/system-workgraph-observability/rkat-rest",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "system_shared_realm",
                test_name: "workgraph_sqlite_shared_realm_observability_roundtrip",
                features: &[],
                all_features: false,
            },
        }),
        "realm-config-inheritance" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Hierarchical realm config inheritance (real fs + sqlite)",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "system_realm_inheritance",
                test_name: "realm_config_inheritance_real_fs_chain",
                features: &[],
                all_features: false,
            },
        }),
        "surface-rkat-help" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Surface smoke: rkat --help",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "run",
                    "-p",
                    "rkat",
                    "--no-default-features",
                    "--features",
                    "session-store",
                    "--bin",
                    "rkat",
                    "--",
                    "--help",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-tests" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Surface smoke: rkat no-default-features tests",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "nextest",
                    "run",
                    "-p",
                    "rkat",
                    "--no-default-features",
                    "--features",
                    "session-store,mcp",
                    "--no-capture",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-rpc-help" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Surface smoke: rkat-rpc --help",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "run",
                    "-p",
                    "meerkat-rpc",
                    "--no-default-features",
                    "--bin",
                    "rkat-rpc",
                    "--",
                    "--help",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-rest-help" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Surface smoke: rkat-rest --help",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "run",
                    "-p",
                    "meerkat-rest",
                    "--no-default-features",
                    "--bin",
                    "rkat-rest",
                    "--",
                    "--help",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "surface-rkat-mcp-help" => Some(&Spec {
            id: None,
            lane: Lane::System,
            title: "Surface smoke: rkat-mcp --help",
            timeout_secs: 300,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "run",
                    "-p",
                    "meerkat-mcp-server",
                    "--no-default-features",
                    "--bin",
                    "rkat-mcp",
                    "--",
                    "--help",
                ],
                output_policy: OutputPolicy::ExitOnly,
            },
        }),
        "agent-mob-tools" => Some(&Spec {
            id: None,
            lane: Lane::Live,
            title: "Agent mob tools live suite",
            timeout_secs: 1800,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "meerkat-integration-tests",
                    "--features",
                    "integration-real-tests",
                    "--test",
                    "live_mob_tools",
                    "--",
                    "--ignored",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "cli-structured-output" => Some(&Spec {
            id: None,
            lane: Lane::Live,
            title: "CLI structured output live regression",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_cli_structured_output",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "provider-tool-schema-compat" => Some(&Spec {
            id: None,
            lane: Lane::Live,
            title: "Provider tool-schema compatibility live acceptance",
            timeout_secs: 1800,
            required_env: &[
                &["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"],
                &["RKAT_GEMINI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY"],
            ],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "meerkat-integration-tests",
                    "--test",
                    "provider_tool_schema_compat",
                    "--",
                    "--ignored",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "surface-build-fixtures-live" => Some(&Spec {
            id: None,
            lane: Lane::Live,
            title: "Surface fixture binaries live suite",
            timeout_secs: 1200,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "surface-build-fixtures",
                    "--test",
                    "live_roundtrip",
                    "--",
                    "--ignored",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "rust-sdk-persist-resume" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Native Rust SDK session persistence and resume",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat",
                test_target: "smoke_meerkat_sdk",
                test_name: "e2e_smoke_session_persist_and_resume",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "rust-sdk-hooks" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Native Rust SDK hooks pipeline",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat",
                test_target: "smoke_meerkat_sdk",
                test_name: "e2e_smoke_hooks_pipeline",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-storage-split-brain" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "CLI storage split-brain refusal and recovery",
            timeout_secs: 600,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat"],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "rkat",
                    "--features",
                    "integration-real-tests",
                    "--test",
                    "storage_migrate",
                    "split_brain_refuses_without_adopt_root_then_archives_the_other_copy",
                    "--",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "rpc-mob-callback-tools" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "RPC mob deferred callback tools smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_21_mob_callback_tools",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-transport-backpressure" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "RPC transport backpressure smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_22_transport_backpressure",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-dynamic-tool-pickup" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "RPC deferred dynamic tool pickup smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_scenario_23_late_register_on_existing_member",
                features: &[],
                all_features: false,
            },
        }),
        "rpc-deferred-catalog-session" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "RPC deferred catalog direct-session smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-rpc",
                test_target: "live_smoke_rpc",
                test_name: "e2e_direct_session_deferred_callback_tool_flow",
                features: &[],
                all_features: false,
            },
        }),
        "cli-background-job-active-turn" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "CLI background job active-turn smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_001_background_job_active_turn_completion",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "cli-background-job-idle-keepalive" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "CLI background job idle keepalive smoke",
            timeout_secs: 1500,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "rkat",
                test_target: "live_smoke_cli",
                test_name: "e2e_002_background_job_idle_keepalive_completion",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "work-order-evidence-and-register" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Work order closes against item evidence and the responsibility register",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_smoke_work_order_evidence_and_register",
                features: &[],
                all_features: false,
            },
        }),
        "instruction-edit-fresh-run" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Durable instruction edit reaches the next fresh model request",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &["rkat-rpc"],
            pre_commands: &[&["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"]],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_smoke_instruction_edit_fresh_run",
                features: &[],
                all_features: false,
            },
        }),
        "durable-jobs-workgraph-feed" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Durable jobs WorkGraph multi-delivery feed",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-feed/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-feed",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-feed/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_smoke_durable_jobs_workgraph_feed",
                features: &[],
                all_features: false,
            },
        }),
        "durable-jobs-workgraph-recovery" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Durable jobs WorkGraph crash recovery",
            timeout_secs: 900,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[(
                "RKAT_TEST_BIN_RKAT_RPC",
                "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-recovery/rkat-rpc",
            )],
            cargo_bin_env: &[],
            pre_commands: &[
                &["cargo", "build", "-p", "meerkat-rpc", "--bin", "rkat-rpc"],
                &[
                    "mkdir",
                    "-p",
                    "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-recovery",
                ],
                &[
                    "cp",
                    "{cargo_target_dir}/debug/rkat-rpc",
                    "{cargo_target_dir}/e2e-bins/durable-jobs-workgraph-recovery/rkat-rpc",
                ],
            ],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_shared_realm",
                test_name: "e2e_smoke_durable_jobs_workgraph_recovery",
                features: &[],
                all_features: false,
            },
        }),
        "mob-live-smoke" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Mob partial resume collaborative joke smoke",
            // 3 live LLM agents through spawn + 2 send_and_wait (180s send + 90s
            // history each ~= 540s of bounded internal waits) + partial resume +
            // per-member supervisor bridge requests bounded at 60s (raised from
            // 30s in 992572a9a for RBE registration tolerance). The 300s cap was
            // below the test's own internal-timeout budget; raised to 900s to
            // match the sibling live-mob lanes (mob-external-tcp 900s) — no
            // unbounded waits exist (every await is inner-timeout bounded).
            timeout_secs: 900,
            required_env: &[&[
                "RKAT_OPENAI_API_KEY",
                "OPENAI_API_KEY",
                "RKAT_GEMINI_API_KEY",
                "GEMINI_API_KEY",
                "GOOGLE_API_KEY",
                "RKAT_ANTHROPIC_API_KEY",
                "ANTHROPIC_API_KEY",
            ]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_resume",
                test_name: "e2e_smoke_mob_partial_resume_collaborative_joke",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "mob-flow-runtime" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Mob flow runtime smoke suite",
            // The suite drives 18 live multi-model flow scenarios; the heaviest
            // (maximal_matrix) legitimately runs ~552s solo. Running 4 such flows
            // concurrently against a single shared provider key saturates rate
            // limits and slows every in-flight flow past the per-flow deadline,
            // so this lane scenario throttles the in-process flow concurrency to
            // 2 and grants a generous per-flow deadline. The outer budget covers
            // the extra serial waves that the lower concurrency implies.
            timeout_secs: 3600,
            required_env: &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[
                ("MEERKAT_FLOW_RUNTIME_SMOKE_CONCURRENCY", "2"),
                ("MEERKAT_FLOW_RUNTIME_SMOKE_RUN_TIMEOUT_SECS", "1800"),
            ],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::Raw {
                argv: &[
                    "cargo",
                    "test",
                    "-p",
                    "meerkat-mob",
                    "--features",
                    "integration-real-tests",
                    "--test",
                    "smoke_mob_flow_runtime",
                    "--",
                    "--ignored",
                    "--nocapture",
                ],
                output_policy: OutputPolicy::CargoTest,
            },
        }),
        "mob-external-tcp-production-drain" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Mob external TCP production drain smoke",
            // Each smoke scenario builds in its own isolated target dir, so this
            // scenario cold-compiles the large smoke_mob_flow_runtime test binary
            // before running its single live bind+turn. 300s cannot cover a cold
            // build plus a live turn; align with the other mob scenarios' budget.
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_flow_runtime",
                test_name: "e2e_external_tcp_production_drain_bind_and_turn_smoke",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "model-fallback-boundaries" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Explicit fallback boundaries and durable positive switch",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_model_fallback",
                test_name: "model_fallback_boundaries",
                features: &[],
                all_features: false,
            },
        }),
        "model-fallback-context" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Materialized 650k context fallback safety across process restart",
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-integration-tests",
                test_target: "smoke_model_fallback",
                test_name: "model_fallback_context",
                features: &[],
                all_features: false,
            },
        }),
        "mob-idle-burn" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Mob idle-CPU burn gate",
            // Each smoke scenario builds in its own isolated target dir, so
            // this scenario cold-compiles the smoke_mob_idle_burn test binary
            // first. The test then boots a persistent 3-member mob, seeds one
            // ~12MB session document (the size-proportional idle-burn class
            // is invisible with KB fixtures), waits up to 4 minutes for the
            // trailing durable commits to quiesce, and measures a 30s idle
            // CPU-time window. 900s covers cold compile plus that budget. No
            // live provider: members run against a scripted LLM client.
            timeout_secs: 900,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_idle_burn",
                test_name: "e2e_smoke_mob_idle_burn_gate",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        "mob-turn-latency" => Some(&Spec {
            id: None,
            lane: Lane::Smoke,
            title: "Mob HeadCanonical turn storage-cost gate",
            // Each smoke scenario builds in its own isolated target dir, so
            // this scenario cold-compiles the smoke_mob_turn_latency test
            // binary first. The test boots a persistent 3-member mob with
            // SQLite SessionStore + RuntimeStore sharing one HeadCanonical
            // realm DB, grows one member to a ~10MB transcript, and drives
            // identical one-word ordinary turns at a ~256KB and ~10MB
            // member. ASSERTED at both sizes: fixed delta-bounded digest
            // bytes, zero whole-session encode bytes, no whole-BLOB runtime
            // rows, canonical authority presence, bounded committed
            // canonical suffix rows/bytes, and bounded database + WAL
            // growth. CPU/wall are diagnostics only. No live provider:
            // members run against a scripted LLM client.
            timeout_secs: 1200,
            required_env: &[],
            required_bins: &["cargo"],
            cwd: ".",
            env: &[],
            cargo_bin_env: &[],
            pre_commands: &[],
            command: CommandSpec::CargoTest {
                package: "meerkat-mob",
                test_target: "smoke_mob_turn_latency",
                test_name: "e2e_smoke_mob_turn_head_canonical_storage_cost_gate",
                features: &["integration-real-tests"],
                all_features: false,
            },
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ArtifactManifest, ArtifactRequirement, CommandLockMode, CommandSpec, E2ePlan, E2eSelection,
        ExecutionMode, Lane, NodeSetup, OutputPolicy, PACKAGE_TEST_FEATURES, RustTestRequirement,
        SMOKE_ENTRIES, SmokeRuntimeClass, SmokeScheduler, bazel_build_event_provenance,
        build_commands_for_mode, inherited_cargo_build_context, normalize_command_with_env,
        order_smoke_specs_for_runtime, package_test_features, parse_cargo_build_requirement,
        parse_cargo_test_requirement, plan_for_selection, pre_command_lock_mode, repo_cargo,
        require_built_by_recorded_invocation, run_command, sanitize_artifact_key, scenario_env,
        scenario_spec, smoke_runtime_class, smoke_test_filter_for_selection, source_revision_key,
        suite_spec, workspace_root,
    };
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;
    use std::sync::Arc;
    use tokio::sync::Semaphore;
    use tokio::time::{Duration, timeout};

    fn build_event_fixture_paths(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
        let workspace = temp.path().join("workspace");
        let output_base = temp.path().join("output-base");
        let bazel_bin = output_base.join("execroot/_main/bazel-out/darwin_arm64-fastbuild/bin");
        std::fs::create_dir_all(&workspace).expect("create fixture workspace");
        std::fs::create_dir_all(&bazel_bin).expect("create fixture bazel-bin");
        (workspace, output_base.join("build-events.json"), bazel_bin)
    }

    #[test]
    fn build_event_provenance_binds_successful_invocation_workspace_and_config() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (workspace, bep, bazel_bin) = build_event_fixture_paths(&temp);
        let events = [
            format!(
                r#"{{"id":{{"started":{{}}}},"started":{{"uuid":"abc","command":"build","workspaceDirectory":{workspace}}}}}"#,
                workspace = serde_json::to_string(
                    workspace.to_str().expect("utf8 fixture workspace")
                )
                .expect("encode workspace"),
            ),
            r#"{"id":{"namedSet":{"id":"0"}},"namedSetOfFiles":{"files":[{"name":"crates/meerkat-mob/smoke_mob_turn_latency_test","uri":"file:///x","pathPrefix":["bazel-out","darwin_arm64-fastbuild","bin"]}]}}"#.to_string(),
            r#"{"id":{"namedSet":{"id":"1"}},"namedSetOfFiles":{"files":[{"name":"crates/meerkat-cli/rkat","pathPrefix":["bazel-out","darwin_arm64-fastbuild","bin"]}],"fileSets":[{"id":"0"}]}}"#.to_string(),
            r#"{"id":{"buildFinished":{}},"finished":{"overallSuccess":true}}"#.to_string(),
        ]
        .join("\n");
        std::fs::write(&bep, format!("{events}\n")).expect("write BEP fixture");
        let provenance =
            bazel_build_event_provenance(&bep, &workspace, &bazel_bin).expect("parse BEP");
        assert_eq!(provenance.invocation_id, "abc");
        assert_eq!(
            provenance.bazel_bin_prefix,
            "bazel-out/darwin_arm64-fastbuild/bin"
        );
        assert!(
            require_built_by_recorded_invocation(
                Some(&provenance),
                "crates/meerkat-cli/rkat",
                "rkat"
            )
            .is_ok()
        );
        let refusal = require_built_by_recorded_invocation(
            Some(&provenance),
            "crates/meerkat-mob/smoke_mob_idle_burn_test",
            "meerkat-mob:smoke_mob_idle_burn",
        )
        .expect_err("artifact absent from the invocation must refuse");
        assert!(
            refusal.contains(
                "Bazel e2e artifact for meerkat-mob:smoke_mob_idle_burn \
                 (bazel-out/darwin_arm64-fastbuild/bin/crates/meerkat-mob/smoke_mob_idle_burn_test) \
                 is not an output of foundation invocation abc"
            ),
            "{refusal}"
        );
        // No recorded provenance (runfiles flow): the check stands down.
        assert!(require_built_by_recorded_invocation(None, "anything", "label").is_ok());
    }

    #[test]
    fn build_event_provenance_refuses_partial_failed_or_wrong_config_streams() {
        let temp = tempfile::tempdir().expect("tempdir");
        let (workspace, bep, bazel_bin) = build_event_fixture_paths(&temp);
        let started = format!(
            r#"{{"id":{{"started":{{}}}},"started":{{"uuid":"abc","command":"build","workspaceDirectory":{}}}}}"#,
            serde_json::to_string(workspace.to_str().expect("utf8 fixture workspace"))
                .expect("encode workspace")
        );
        let output = r#"{"id":{"namedSet":{"id":"0"}},"namedSetOfFiles":{"files":[{"name":"crates/meerkat-cli/rkat","pathPrefix":["bazel-out","other-config","bin"]}]}}"#;

        std::fs::write(&bep, format!("{started}\n{output}\n")).expect("write partial BEP");
        let error = bazel_build_event_provenance(&bep, &workspace, &bazel_bin)
            .expect_err("a partial BEP stream must refuse");
        assert!(error.contains("no successful buildFinished"), "{error}");

        std::fs::write(
            &bep,
            format!(
                "{started}\n{output}\n{}\n",
                r#"{"id":{"buildFinished":{}},"finished":{"overallSuccess":false}}"#
            ),
        )
        .expect("write failed BEP");
        let error = bazel_build_event_provenance(&bep, &workspace, &bazel_bin)
            .expect_err("a failed BEP stream must refuse");
        assert!(error.contains("no successful buildFinished"), "{error}");

        std::fs::write(
            &bep,
            format!(
                "{started}\n{output}\n{}\n",
                r#"{"id":{"buildFinished":{}},"finished":{"overallSuccess":true}}"#
            ),
        )
        .expect("write wrong-config BEP");
        let provenance =
            bazel_build_event_provenance(&bep, &workspace, &bazel_bin).expect("complete BEP");
        let error = require_built_by_recorded_invocation(
            Some(&provenance),
            "crates/meerkat-cli/rkat",
            "rkat",
        )
        .expect_err("an output from another configuration must refuse");
        assert!(error.contains("another configuration"), "{error}");

        let foreign_workspace = temp.path().join("foreign-workspace");
        std::fs::create_dir(&foreign_workspace).expect("create foreign workspace");
        let error = bazel_build_event_provenance(&bep, &foreign_workspace, &bazel_bin)
            .expect_err("a receipt from another workspace must refuse");
        assert!(error.contains("belongs to workspace"), "{error}");

        let foreign_bep = temp.path().join("foreign-build-events.json");
        std::fs::copy(&bep, &foreign_bep).expect("copy BEP outside output base");
        let error = bazel_build_event_provenance(&foreign_bep, &workspace, &bazel_bin)
            .expect_err("a receipt outside the current output base must refuse");
        assert!(error.contains("outside the current output base"), "{error}");
    }

    /// The e2e-system lane prebuilds (scripts/run-build-backend-lane,
    /// `prebuild_e2e_system_bins`) exactly the binaries the suites in
    /// tests/e2e_system_lane.rs build as cargo-build pre-commands inside their
    /// behaviour timeouts: a suite's build missing from the prebuild runs cold
    /// inside its timeout again, and a prebuild no suite needs is stale.
    #[test]
    fn system_lane_prebuild_builds_exactly_the_system_suites_pre_command_binaries() {
        let root = workspace_root();
        let script_path = root.join("scripts/run-build-backend-lane");
        let lane_path = root.join("tests/integration/tests/e2e_system_lane.rs");
        let (Ok(script), Ok(lane)) = (
            std::fs::read_to_string(&script_path),
            std::fs::read_to_string(&lane_path),
        ) else {
            // The Bazel unit target's runfiles do not carry scripts/; the
            // Cargo unit lane runs this drift gate on every CI push.
            eprintln!(
                "skipping system prebuild coverage: {} or {} not present in this sandbox",
                script_path.display(),
                lane_path.display()
            );
            return;
        };

        // Each `system_suite!(test_name, "suite")` wires one suite.
        let suites: Vec<&str> = lane
            .split("system_suite!(")
            .skip(1)
            .map(|invocation| {
                invocation
                    .split('"')
                    .nth(1)
                    .expect("every system_suite! names its suite")
            })
            .collect();
        assert!(
            !suites.is_empty(),
            "no system suites found in {}",
            lane_path.display()
        );
        let mut needed = BTreeSet::new();
        for suite in &suites {
            let spec =
                suite_spec(suite).unwrap_or_else(|| panic!("system suite '{suite}' has no spec"));
            assert!(
                matches!(spec.lane, Lane::System),
                "'{suite}' is not a system suite"
            );
            needed.extend(
                spec.pre_commands
                    .iter()
                    .filter_map(|command| parse_cargo_build_requirement(command)),
            );
        }

        let body = script
            .split("prebuild_e2e_system_bins() {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("prebuild_e2e_system_bins is defined");
        let prebuilt: BTreeSet<_> = body
            .lines()
            .filter_map(|line| line.trim().strip_prefix("\"${cargo_bin}\" "))
            .map(|arguments| {
                let command: Vec<&str> = std::iter::once("cargo")
                    .chain(arguments.split_whitespace())
                    .collect();
                parse_cargo_build_requirement(&command)
                    .unwrap_or_else(|| panic!("not a cargo build of one binary: {arguments}"))
            })
            .collect();

        let missing: Vec<_> = needed.difference(&prebuilt).collect();
        let stale: Vec<_> = prebuilt.difference(&needed).collect();
        assert!(
            missing.is_empty() && stale.is_empty(),
            "prebuild_e2e_system_bins is out of step with the system suites' pre-commands; \
             missing: {missing:?}; stale: {stale:?}"
        );
    }

    /// PACKAGE_TEST_FEATURES equals every workspace package's test features as
    /// cargo metadata gives them: the features its
    /// `[package.metadata.meerkat.standalone-tests]` lists, then
    /// `workspace-tests` when it declares that feature.
    #[test]
    fn package_test_features_match_cargo_metadata() {
        let cargo = repo_cargo();
        if !cargo.exists() || !workspace_root().join(".git").exists() {
            // scripts/repo-cargo asks git for the checkout, and the Bazel
            // unit target runs in a runfiles tree, which is none (it may
            // carry scripts/, it never carries .git); the Cargo unit lane
            // runs this drift gate on every CI push.
            eprintln!(
                "skipping the test-feature table check: {} cannot run in this sandbox",
                cargo.display()
            );
            return;
        }
        let output = std::process::Command::new(cargo)
            .args(["metadata", "--format-version=1", "--no-deps"])
            .current_dir(workspace_root())
            .output()
            .expect("run cargo metadata");
        assert!(
            output.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("cargo metadata prints JSON");
        let mut expected = BTreeMap::new();
        for package in metadata["packages"].as_array().expect("packages") {
            let mut features: Vec<String> = Vec::new();
            for feature in package["metadata"]["meerkat"]["standalone-tests"]["features"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
            {
                if !features.iter().any(|existing| existing == feature) {
                    features.push(feature.to_string());
                }
            }
            if package["features"].get("workspace-tests").is_some() {
                features.push("workspace-tests".to_string());
            }
            if !features.is_empty() {
                let name = package["name"].as_str().expect("package name");
                expected.insert(name.to_string(), features);
            }
        }
        let table: BTreeMap<String, Vec<String>> = PACKAGE_TEST_FEATURES
            .iter()
            .map(|(name, features)| {
                (
                    (*name).to_string(),
                    features
                        .iter()
                        .map(|feature| (*feature).to_string())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            table, expected,
            "PACKAGE_TEST_FEATURES is out of step with the packages' test features"
        );
        for (package, features) in PACKAGE_TEST_FEATURES {
            assert_eq!(package_test_features(package), *features);
        }
    }

    /// The e2e-system lane prebuilds (scripts/run-build-backend-lane,
    /// `prebuild_e2e_system_rkat_tests` and `prebuild_e2e_system_other_tests`)
    /// the test target of every cargo-test suite in tests/e2e_system_lane.rs,
    /// with the suite's own package and features: a target missing from the
    /// prebuild compiles inside its first suite's behaviour timeout.
    #[test]
    fn system_lane_prebuild_builds_every_system_suites_test_target() {
        let root = workspace_root();
        let script_path = root.join("scripts/run-build-backend-lane");
        let lane_path = root.join("tests/integration/tests/e2e_system_lane.rs");
        let (Ok(script), Ok(lane)) = (
            std::fs::read_to_string(&script_path),
            std::fs::read_to_string(&lane_path),
        ) else {
            // The Bazel unit target's runfiles do not carry scripts/; the
            // Cargo unit lane runs this drift gate on every CI push.
            eprintln!(
                "skipping system test-target prebuild coverage: {} or {} not present in this sandbox",
                script_path.display(),
                lane_path.display()
            );
            return;
        };

        let mut needed = BTreeSet::new();
        for invocation in lane.split("system_suite!(").skip(1) {
            let suite = invocation
                .split('"')
                .nth(1)
                .expect("every system_suite! names its suite");
            let spec =
                suite_spec(suite).unwrap_or_else(|| panic!("system suite '{suite}' has no spec"));
            if let CommandSpec::CargoTest {
                package,
                test_target,
                features,
                all_features,
                ..
            } = spec.command
            {
                // The nested command adds the package's test features.
                let mut requirement =
                    RustTestRequirement::new(package, test_target, features, all_features);
                requirement.features.extend(
                    package_test_features(package)
                        .iter()
                        .map(|feature| (*feature).to_string()),
                );
                needed.insert(requirement);
            }
        }
        assert!(
            !needed.is_empty(),
            "no cargo-test system suites found in {}",
            lane_path.display()
        );

        let mut prebuilt = BTreeSet::new();
        for function in [
            "prebuild_e2e_system_rkat_tests",
            "prebuild_e2e_system_other_tests",
        ] {
            // Each entry is one command continued over several lines.
            let body = script
                .split(&format!("{function}() {{"))
                .nth(1)
                .and_then(|rest| rest.split("\n}").next())
                .unwrap_or_else(|| panic!("{function} is defined"))
                .replace("\\\n", " ");
            prebuilt.extend(
                body.lines()
                    .filter_map(|line| line.trim().strip_prefix("\"${cargo_bin}\" "))
                    .map(|arguments| {
                        let command: Vec<&str> = std::iter::once("cargo")
                            .chain(arguments.split_whitespace())
                            .collect();
                        assert!(command.contains(&"--no-run"), "not a prebuild: {arguments}");
                        parse_cargo_test_requirement(&command).unwrap_or_else(|| {
                            panic!("not a cargo test build of one target: {arguments}")
                        })
                    }),
            );
        }

        let missing: Vec<_> = needed.difference(&prebuilt).collect();
        assert!(
            missing.is_empty(),
            "the e2e-system prebuild misses system suites' test targets: {missing:?}"
        );
    }

    /// Whether `pid` names a process that is running (not gone, and not a
    /// zombie awaiting its parent's reap).
    #[cfg(unix)]
    fn process_running(pid: u32) -> bool {
        let output = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("run ps");
        let stat = String::from_utf8_lossy(&output.stdout);
        let stat = stat.trim();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    /// A shell command that backgrounds a `sleep` which never ends on its
    /// own, reports the sleep's pid on the FIFO `pid_fifo` (see
    /// [`DescendantWatch`]), and waits. The sleep keeps the FIFO open for
    /// writing for as long as it lives; the shell closes its own copy once
    /// the pid is written.
    #[cfg(unix)]
    fn backgrounding_command(pid_fifo: &std::path::Path) -> Vec<String> {
        vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!(
                "exec 3>'{}'; sleep 2147483647 & echo $! >&3; exec 3>&-; wait",
                pid_fifo.display()
            ),
        ]
    }

    /// Make the FIFO a [`backgrounding_command`] reports on.
    #[cfg(unix)]
    fn make_pid_fifo(dir: &std::path::Path) -> PathBuf {
        let fifo = dir.join("descendant.pid");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).expect("make the pid FIFO");
        fifo
    }

    /// The reading end of a [`backgrounding_command`]'s FIFO. Its pid signals
    /// readiness; EOF signals closure of the last writer, not process exit.
    /// After EOF, the process predicate must observe exit within a five-second
    /// retry budget starting at the first live observation. This does not bound
    /// blocking FIFO reads or OS latency in `ps`. Closing the FIFO cannot pass
    /// a live process.
    #[cfg(unix)]
    struct DescendantWatch {
        pid: u32,
        fifo: std::io::BufReader<std::fs::File>,
    }

    #[cfg(unix)]
    impl DescendantWatch {
        /// Block until the command reports its descendant, which then runs.
        fn open(pid_fifo: &std::path::Path) -> Self {
            use std::io::BufRead;
            let mut fifo =
                std::io::BufReader::new(std::fs::File::open(pid_fifo).expect("open the pid FIFO"));
            let mut line = String::new();
            fifo.read_line(&mut line)
                .expect("read the descendant's pid");
            let pid = line
                .trim()
                .parse::<u32>()
                .unwrap_or_else(|_| panic!("the command reports a pid: {line:?}"));
            assert!(
                process_running(pid),
                "the descendant {pid} runs before any kill"
            );
            Self { pid, fifo }
        }

        /// After FIFO closure, retry the process predicate within a fixed budget.
        fn wait_until_gone(self, what: &str) {
            let mut deadline = None;
            self.wait_until_gone_with(what, process_running, || {
                let deadline = deadline
                    .get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(5));
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return false;
                }
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
                true
            });
        }

        fn wait_until_gone_with(
            mut self,
            what: &str,
            mut running: impl FnMut(u32) -> bool,
            mut wait_again: impl FnMut() -> bool,
        ) {
            use std::io::Read;
            let mut rest = Vec::new();
            self.fifo
                .read_to_end(&mut rest)
                .expect("read the pid FIFO to its end");
            assert!(rest.is_empty(), "{what}: unexpected FIFO output {rest:?}");
            while running(self.pid) {
                assert!(
                    wait_again(),
                    "{what}: descendant {} closed the FIFO but did not exit before the deadline",
                    self.pid
                );
            }
        }
    }

    #[cfg(unix)]
    fn closed_fifo_watch() -> (tempfile::TempDir, DescendantWatch) {
        use std::io::Write;
        let temp = tempfile::tempdir().expect("temp dir");
        let pid_fifo = make_pid_fifo(temp.path());
        let writer_fifo = pid_fifo.clone();
        let writer = std::thread::spawn(move || {
            let mut fifo = std::fs::File::create(writer_fifo).expect("open the FIFO writer");
            writeln!(fifo, "{}", std::process::id()).expect("report the live test process");
        });
        let watch = DescendantWatch::open(&pid_fifo);
        writer.join().expect("close the last FIFO writer");
        (temp, watch)
    }

    #[cfg(unix)]
    #[test]
    fn descendant_watch_waits_for_delayed_exit_after_fifo_close() {
        let (_temp, watch) = closed_fifo_watch();
        let mut observations = 0;
        let mut waits = 0;
        watch.wait_until_gone_with(
            "controlled delayed exit",
            |pid| {
                assert_eq!(pid, std::process::id());
                observations += 1;
                observations == 1
            },
            || {
                waits += 1;
                assert_eq!(waits, 1);
                true
            },
        );
        assert_eq!(observations, 2, "observe live, then exited");
        assert_eq!(waits, 1, "wait only after a live observation");
    }

    #[cfg(unix)]
    #[test]
    fn descendant_watch_refuses_live_process_after_fifo_close_at_deadline() {
        let (_temp, watch) = closed_fifo_watch();
        let mut observations = 0;
        let mut deadline_checks = 0;
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            watch.wait_until_gone_with(
                "closed FIFO with a live process",
                |pid| {
                    observations += 1;
                    assert_eq!(pid, std::process::id());
                    process_running(pid)
                },
                || {
                    deadline_checks += 1;
                    deadline_checks < 2
                },
            );
        }));
        assert!(
            failure.is_err(),
            "FIFO closure must not accept a live process"
        );
        assert_eq!(observations, 2, "keep checking the actual live process");
        assert_eq!(deadline_checks, 2, "fail only when the deadline is reached");
        assert!(process_running(std::process::id()));
    }

    /// A command that outlives its timeout is killed with everything it
    /// started: repo-cargo's cargo and rustc are its descendants, which
    /// killing the direct child alone would leave running.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_timed_out_command_leaves_nothing_it_started_running() {
        let temp = tempfile::tempdir().expect("temp dir");
        let pid_fifo = make_pid_fifo(temp.path());
        let command = backgrounding_command(&pid_fifo);
        let cwd = temp.path().to_path_buf();
        let run = tokio::spawn(async move { run_command(&command, &cwd, &[], 5).await });
        let descendant = tokio::task::spawn_blocking(move || DescendantWatch::open(&pid_fifo))
            .await
            .expect("wait for the descendant");
        let error = run
            .await
            .expect("run task")
            .err()
            .expect("the command outlives its timeout");
        assert!(error.contains("timed out"), "{error}");
        tokio::task::spawn_blocking(move || descendant.wait_until_gone("a timed-out command"))
            .await
            .expect("wait for the descendant to exit");
    }

    /// Run by [`an_interrupted_harness_leaves_nothing_it_started_running`],
    /// which re-executes this test binary for it; it does nothing otherwise.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "helper process for an_interrupted_harness_leaves_nothing_it_started_running"]
    async fn interrupt_helper_runs_a_command_until_interrupted() {
        let Some(dir) = std::env::var_os(INTERRUPT_HELPER_DIR) else {
            return;
        };
        let dir = PathBuf::from(dir);
        let command = backgrounding_command(&dir.join("descendant.pid"));
        let _ = run_command(&command, &dir, &[], 600).await;
    }

    #[cfg(unix)]
    const INTERRUPT_HELPER_DIR: &str = "MEERKAT_E2E_INTERRUPT_HELPER_DIR";

    /// An interrupted harness (Ctrl-C's SIGINT, the SIGTERM a runner
    /// forwards, a SIGHUP) runs no destructors. The command's group is out of
    /// reach of the signal sent to the harness, so the interrupt handler
    /// kills it before the harness exits: nothing the command started keeps
    /// running.
    ///
    /// Readiness and harness exit use explicit signals; descendant exit uses
    /// a bounded process-predicate retry after FIFO closure. The helper is
    /// signalled only once it is interruptible: its handler is installed
    /// before its command spawns, the command's group is registered under
    /// the same lock the handler takes, and the command reports its
    /// descendant only after it spawned. The helper's exit status is its
    /// handler's: the handler holds the command registry through
    /// `process::exit`, so the helper's test cannot finish (and exit 0) after
    /// its command dies (#1243).
    #[cfg(unix)]
    #[test]
    fn an_interrupted_harness_leaves_nothing_it_started_running() {
        use nix::sys::signal::Signal;
        for (signal, code) in [
            (Signal::SIGINT, 130),
            (Signal::SIGTERM, 143),
            (Signal::SIGHUP, 129),
        ] {
            let temp = tempfile::tempdir().expect("temp dir");
            let pid_fifo = make_pid_fifo(temp.path());
            let mut helper = HelperHarness(
                std::process::Command::new(std::env::current_exe().expect("this test binary"))
                    .args([
                        "--exact",
                        "e2e_lanes::tests::interrupt_helper_runs_a_command_until_interrupted",
                        "--ignored",
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .env(INTERRUPT_HELPER_DIR, temp.path())
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("start the helper harness"),
            );
            let descendant = DescendantWatch::open(&pid_fifo);
            nix::sys::signal::kill(helper.pid(), signal)
                .unwrap_or_else(|error| panic!("deliver {signal} to the helper: {error}"));
            let status = helper.0.wait().expect("wait for the helper to exit");
            assert_eq!(status.code(), Some(code), "{signal}: {status:?}");
            descendant.wait_until_gone(&format!("a harness interrupted by {signal}"));
        }
    }

    /// The helper harness of
    /// [`an_interrupted_harness_leaves_nothing_it_started_running`]. If the
    /// test fails before the helper exits, dropping this stops it with
    /// SIGTERM, so its interrupt handler still kills the command group it
    /// started, and reaps it. (Without the handler, SIGTERM's default action
    /// ends it just the same.)
    #[cfg(unix)]
    struct HelperHarness(std::process::Child);

    #[cfg(unix)]
    impl HelperHarness {
        fn pid(&self) -> nix::unistd::Pid {
            nix::unistd::Pid::from_raw(
                i32::try_from(self.0.id()).expect("the helper's pid fits a pid_t"),
            )
        }
    }

    #[cfg(unix)]
    impl Drop for HelperHarness {
        fn drop(&mut self) {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            let _ = nix::sys::signal::kill(self.pid(), nix::sys::signal::Signal::SIGTERM);
            let _ = self.0.wait();
        }
    }

    /// Every artifact the smoke-lane plan can require from bazel-bin must be
    /// built by the standard e2e-smoke foundation selector in
    /// scripts/buildbuddy-bazel-poc — an omission means the lane either
    /// fails at materialize time (with BEP provenance) or, before that
    /// check existed, silently ran a stale binary from the warm output
    /// base. This pins the script's target list against the requirement
    /// map.
    #[test]
    fn smoke_foundation_selector_covers_every_smoke_plan_bazel_artifact() {
        let script_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/buildbuddy-bazel-poc");
        let Ok(script) = std::fs::read_to_string(&script_path) else {
            // The Bazel unit target's runfiles do not carry scripts/; the
            // Cargo unit lane runs this drift gate on every CI push.
            eprintln!(
                "skipping selector coverage: {} not present in this sandbox",
                script_path.display()
            );
            return;
        };
        let selector_line = script
            .lines()
            .filter(|line| line.trim_start().starts_with("default_target="))
            .find(|line| line.contains("e2e_smoke_lane_test"))
            .expect("e2e-smoke-rbe selector line present");

        // Bin-dir-relative "pkg/target" → bazel label "//pkg:target".
        let label_of = |relative: &str| {
            let (package, target) = relative
                .rsplit_once('/')
                .expect("bazel-bin-relative artifact path has a package prefix");
            format!("//{package}:{target}")
        };

        let selection = E2eSelection::Lane(Lane::Smoke);
        let plan = plan_for_selection(&selection).expect("smoke plan");
        for requirement in &plan.requirements {
            let label = match requirement {
                ArtifactRequirement::RustBin(requirement) => label_of(
                    super::bazel_rust_bin_relative(&requirement.bin)
                        .unwrap_or_else(|| panic!("unmapped Rust bin {}", requirement.bin)),
                ),
                ArtifactRequirement::RustTest(requirement) => label_of(
                    super::bazel_rust_test_relative(&requirement.key())
                        .expect("smoke plan requires a mapped Rust test"),
                ),
                ArtifactRequirement::NodeBuild { .. } | ArtifactRequirement::PythonEnv { .. } => {
                    continue;
                }
            };
            assert!(
                selector_line.contains(&label),
                "smoke plan requires {label}, but the e2e-smoke-rbe foundation selector \
                 in scripts/buildbuddy-bazel-poc does not build it — a warm output base \
                 would serve a stale binary (or fail provenance) for it"
            );
        }
    }

    #[test]
    fn artifact_keys_are_stable_for_scenario_targets() {
        assert_eq!(
            sanitize_artifact_key("Surface smoke: rkat-rpc --help"),
            "surface-smoke-rkat-rpc-help"
        );
        assert_eq!(sanitize_artifact_key("56 RPC/rest"), "56-rpc-rest");
    }

    #[test]
    fn command_normalization_uses_scenario_target_dir_from_env() {
        let env = vec![(
            "CARGO_TARGET_DIR".to_string(),
            "/tmp/meerkat-e2e-scenario-target".to_string(),
        )];
        let argv =
            normalize_command_with_env(&["cargo", "run", "{cargo_target_dir}/debug/rkat"], &env);
        assert_eq!(argv[0], repo_cargo().display().to_string());
        assert_eq!(argv[2], "/tmp/meerkat-e2e-scenario-target/debug/rkat");
    }

    #[test]
    fn system_scenarios_retain_the_shared_parent_rust_lane() {
        let temp = tempfile::tempdir().expect("tempdir");
        let system = suite_spec("cli-capabilities-and-config").expect("system spec");
        let system_env = scenario_env(system, temp.path(), ExecutionMode::Cargo, None)
            .expect("system scenario env");
        assert!(system_env.iter().all(|(key, _)| key != "RUST_LANE_ID"));

        let smoke = scenario_spec(15).expect("smoke spec");
        let smoke_env = scenario_env(smoke, temp.path(), ExecutionMode::Cargo, None)
            .expect("smoke scenario env");
        assert!(smoke_env.iter().any(|(key, _)| key == "RUST_LANE_ID"));
    }

    #[test]
    fn nested_cargo_drops_only_outer_build_context() {
        for key in [
            "CARGO",
            "CARGO_MANIFEST_DIR",
            "CARGO_PKG_NAME",
            "CARGO_BIN_EXE_e2e_artifacts",
        ] {
            assert!(
                inherited_cargo_build_context(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
        for key in [
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "CARGO_INCREMENTAL",
            "CARGO_REGISTRY_TOKEN",
            "RUSTC",
        ] {
            assert!(
                !inherited_cargo_build_context(std::ffi::OsStr::new(key)),
                "{key}"
            );
        }
    }

    #[test]
    fn source_revision_key_is_path_safe() {
        let key = source_revision_key();
        assert!(!key.is_empty());
        assert!(
            key.chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
        );
    }

    #[test]
    fn numbered_catalog_covers_matrix_ids() {
        let ids = (15..=56)
            .filter(|id| scenario_spec(*id).is_some())
            .collect::<Vec<_>>();
        assert_eq!(ids, (15..=56).collect::<Vec<_>>());
        assert_eq!(ids.len(), 42);
    }

    #[test]
    fn live_and_smoke_counts_match_expected_split() {
        let live = (15..=56)
            .filter(|id| scenario_spec(*id).map(|spec| spec.lane) == Some(Lane::Live))
            .count();
        let smoke = (15..=56)
            .filter(|id| scenario_spec(*id).map(|spec| spec.lane) == Some(Lane::Smoke))
            .count();
        let system = (15..=56)
            .filter(|id| scenario_spec(*id).map(|spec| spec.lane) == Some(Lane::System))
            .count();
        assert_eq!(live, 17);
        assert_eq!(smoke, 24);
        assert_eq!(system, 1);
    }

    #[test]
    fn shared_setup_pre_commands_use_cross_process_locks() {
        assert_eq!(
            pre_command_lock_mode(&["/bin/sh", "-c", "test -d node_modules || npm ci"]),
            CommandLockMode::Shared
        );
        assert_eq!(
            pre_command_lock_mode(&["npm", "install", "--no-audit", "--no-fund"]),
            CommandLockMode::Shared
        );
        assert_eq!(
            pre_command_lock_mode(&["npm", "run", "build"]),
            CommandLockMode::Shared
        );
        assert_eq!(
            pre_command_lock_mode(&[
                "/bin/sh",
                "-c",
                "${MEERKAT_PYTHON_BIN:-python3} -c 'import pytest' >/dev/null 2>&1 || ${MEERKAT_PYTHON_BIN:-python3} -m pip install -e \".[dev]\"",
            ]),
            CommandLockMode::Shared
        );
    }

    #[test]
    fn scenario_local_cargo_builds_remain_parallelizable() {
        assert_eq!(
            pre_command_lock_mode(&["cargo", "build", "-p", "meerkat-rpc"]),
            CommandLockMode::ScenarioLocal
        );
        assert_eq!(
            pre_command_lock_mode(&["/bin/sh", "-c", "echo {cargo_target_dir}"]),
            CommandLockMode::ScenarioLocal
        );
    }

    #[test]
    fn smoke_selection_supports_scenario_suite_and_test_name() {
        assert_eq!(
            smoke_test_filter_for_selection(&E2eSelection::Scenario(49)).unwrap(),
            Some("e2e_smoke_s49_".to_string())
        );
        assert_eq!(
            smoke_test_filter_for_selection(&E2eSelection::Suite("mob-live-smoke".to_string()))
                .unwrap(),
            Some("e2e_smoke_mob_live_smoke".to_string())
        );

        let plan = plan_for_selection(&E2eSelection::SmokeTest(
            "e2e_smoke_mob_live_smoke".to_string(),
        ))
        .unwrap();
        assert_eq!(plan.specs.len(), 1);
        assert_eq!(plan.specs[0].suite.as_deref(), Some("mob-live-smoke"));
    }

    #[test]
    fn durable_jobs_workgraph_scenarios_are_first_class_smoke_suites() {
        for (suite, test_name) in [
            (
                "durable-jobs-workgraph-feed",
                "e2e_smoke_durable_jobs_workgraph_feed",
            ),
            (
                "durable-jobs-workgraph-recovery",
                "e2e_smoke_durable_jobs_workgraph_recovery",
            ),
        ] {
            assert_eq!(
                smoke_test_filter_for_selection(&E2eSelection::Suite(suite.to_string())).unwrap(),
                Some(test_name.to_string()),
            );
            let plan = plan_for_selection(&E2eSelection::SmokeTest(test_name.to_string())).unwrap();
            assert_eq!(plan.specs.len(), 1);
            assert_eq!(plan.specs[0].suite.as_deref(), Some(suite));
        }
    }

    #[test]
    fn smoke_filter_rejects_invalid_selectors() {
        let non_smoke = smoke_test_filter_for_selection(&E2eSelection::Scenario(15)).unwrap_err();
        assert!(non_smoke.contains("not the e2e-smoke lane"), "{non_smoke}");

        let unknown = smoke_test_filter_for_selection(&E2eSelection::Scenario(9999)).unwrap_err();
        assert!(
            unknown.contains("unknown catalog scenario id 9999"),
            "{unknown}"
        );

        let typo = smoke_test_filter_for_selection(&E2eSelection::SmokeTest(
            "e2e_smoke_s62_typo".to_string(),
        ))
        .unwrap_err();
        assert!(typo.contains("unknown e2e-smoke test"), "{typo}");
    }

    #[test]
    fn smoke_lane_plan_uses_single_smoke_entry_catalog() {
        let plan = plan_for_selection(&E2eSelection::Lane(Lane::Smoke)).unwrap();
        assert_eq!(plan.specs.len(), SMOKE_ENTRIES.len());

        let planned_ids = plan
            .specs
            .iter()
            .filter_map(|spec| spec.id)
            .collect::<BTreeSet<_>>();
        let planned_suites = plan
            .specs
            .iter()
            .filter_map(|spec| spec.suite.as_deref())
            .collect::<BTreeSet<_>>();
        let mut test_names = BTreeSet::new();

        for entry in SMOKE_ENTRIES {
            assert!(
                test_names.insert(entry.test_name()),
                "duplicate smoke test name {}",
                entry.test_name()
            );
            match entry {
                super::SmokeEntry::Scenario { id, .. } => {
                    assert!(planned_ids.contains(id), "missing smoke scenario {id}");
                }
                super::SmokeEntry::Suite { suite, .. } => {
                    assert!(
                        planned_suites.contains(suite),
                        "missing smoke suite {suite}"
                    );
                }
            }
        }
    }

    #[test]
    fn mob_fork_off_smoke_is_one_anthropic_key_shard() {
        let spec = scenario_spec(96).expect("mob fork_off live vertical scenario");
        assert_eq!(spec.lane, Lane::Smoke);
        assert_eq!(
            spec.required_env,
            &[&["RKAT_ANTHROPIC_API_KEY", "ANTHROPIC_API_KEY"]]
        );
        assert_eq!(spec.cwd, ".");
        assert!(spec.pre_commands.is_empty());
        match spec.command {
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            } => {
                assert_eq!(package, "meerkat-integration-tests");
                assert_eq!(test_target, "smoke_mob_fork_off");
                assert_eq!(test_name, "e2e_smoke_s96_mob_fork_off_vertical");
                assert_eq!(features, &["integration-real-tests"]);
                assert!(!all_features);
            }
            _ => panic!("scenario 96 must remain one sequential Cargo test shard"),
        }
    }

    #[test]
    fn gpt_live_public_client_context_smoke_is_one_api_key_shard() {
        let spec = scenario_spec(97).expect("GPT Live public client-context scenario");
        assert_eq!(spec.lane, Lane::Smoke);
        assert_eq!(
            spec.required_env,
            &[&["RKAT_OPENAI_API_KEY", "OPENAI_API_KEY"]]
        );
        assert_eq!(spec.cwd, "tests/live_smoke/browser");
        assert_eq!(
            spec.pre_commands,
            &[
                &["/bin/sh", "-c", "test -d node_modules || npm ci"][..],
                &["npx", "playwright", "install", "chromium"][..],
            ]
        );
        match spec.command {
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            } => {
                assert_eq!(package, "meerkat-integration-tests");
                assert_eq!(test_target, "gpt_live_public_e2e");
                assert_eq!(
                    test_name,
                    "e2e_scenario_97_gpt_live_public_client_context_vertical"
                );
                // The public path must never pull in the deprecated private
                // broker or its operator/Gate0 admission.
                assert_eq!(features, &["openai-live-e2e"]);
                assert!(!all_features);
            }
            _ => panic!("scenario 97 must remain one sequential Cargo test shard"),
        }
        assert_eq!(
            super::bazel_rust_test_relative("meerkat-integration-tests:gpt_live_public_e2e")
                .unwrap(),
            "tests/integration/gpt_live_public_e2e_test"
        );
    }

    #[test]
    fn gpt_live_public_reopen_smoke_shares_scenario_97_composition() {
        let spec = scenario_spec(98).unwrap();
        let sibling = scenario_spec(97).unwrap();
        assert_eq!(spec.lane, Lane::Smoke);
        assert!(super::strict_prereqs_for(spec));
        assert!(super::strict_prereqs_for(sibling));
        assert!(spec.title.contains("real-audio"));
        assert_eq!(spec.required_env, sibling.required_env);
        assert_eq!(spec.cwd, sibling.cwd);
        assert_eq!(spec.env, sibling.env);
        assert_eq!(spec.pre_commands, sibling.pre_commands);
        match spec.command {
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            } => {
                assert_eq!(package, "meerkat-integration-tests");
                assert_eq!(test_target, "gpt_live_public_e2e");
                assert_eq!(
                    test_name,
                    "e2e_scenario_98_gpt_live_public_playback_settlement_and_reopen"
                );
                assert_eq!(features, &["openai-live-e2e"]);
                assert!(!all_features);
            }
            _ => panic!("scenario 98 must remain one sequential Cargo test shard"),
        }
    }

    #[test]
    fn gpt_live_public_concurrent_context_is_a_separate_strict_catalog_shard() {
        let spec = scenario_spec(99).unwrap();
        let sibling = scenario_spec(98).unwrap();
        assert_eq!(spec.lane, Lane::Smoke);
        assert!(super::strict_prereqs_for(spec));
        assert_eq!(spec.required_env, sibling.required_env);
        assert_eq!(spec.cwd, sibling.cwd);
        assert_eq!(spec.env, sibling.env);
        assert_eq!(spec.pre_commands, sibling.pre_commands);
        let selector = "e2e_smoke_s99_gpt_live_public_concurrent_context";
        assert_eq!(
            super::smoke_test_filter_for_selection(&E2eSelection::Scenario(99)).unwrap(),
            Some("e2e_smoke_s99_".to_string())
        );
        assert_eq!(
            super::smoke_test_filter_for_selection(&E2eSelection::SmokeTest(selector.to_string()))
                .unwrap(),
            Some(selector.to_string())
        );
        match spec.command {
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            } => {
                assert_eq!(package, "meerkat-integration-tests");
                assert_eq!(test_target, "gpt_live_public_e2e");
                assert_eq!(
                    test_name,
                    "e2e_scenario_99_gpt_live_public_concurrent_context"
                );
                assert_eq!(features, &["openai-live-e2e"]);
                assert!(!all_features);
            }
            _ => panic!("S99 must use the existing public Live test binary"),
        }
    }

    #[test]
    fn gpt_live_public_voice_scenarios_share_the_public_live_shard_composition() {
        for (id, test_name) in [
            (100, "e2e_scenario_100_gpt_live_public_morning_standup"),
            (101, "e2e_scenario_101_gpt_live_public_busy_backend"),
            (102, "e2e_scenario_102_gpt_live_public_who_are_you"),
            (
                103,
                "e2e_scenario_103_gpt_live_public_interrupt_and_recover",
            ),
            (
                104,
                "e2e_scenario_104_gpt_live_public_handoff_voice_typed_voice",
            ),
            (
                105,
                "e2e_scenario_105_gpt_live_public_fork_and_merge_parallel",
            ),
            (106, "e2e_scenario_106_gpt_live_public_long_haul"),
            (
                107,
                "e2e_scenario_107_gpt_live_public_stuck_close_convergence",
            ),
        ] {
            gpt_live_public_voice_scenario_shares_composition(id, test_name);
        }
    }

    fn gpt_live_public_voice_scenario_shares_composition(id: u16, expected_test_name: &str) {
        let spec = scenario_spec(id).unwrap();
        let sibling = scenario_spec(99).unwrap();
        assert_eq!(spec.lane, Lane::Smoke);
        assert!(super::strict_prereqs_for(spec));
        assert_eq!(spec.required_env, sibling.required_env);
        assert_eq!(spec.cwd, sibling.cwd);
        assert_eq!(spec.env, sibling.env);
        assert_eq!(spec.pre_commands, sibling.pre_commands);
        assert_eq!(
            super::smoke_test_filter_for_selection(&E2eSelection::Scenario(id)).unwrap(),
            Some(format!("e2e_smoke_s{id}_"))
        );
        match spec.command {
            CommandSpec::CargoTest {
                package,
                test_target,
                test_name,
                features,
                all_features,
            } => {
                assert_eq!(package, "meerkat-integration-tests");
                assert_eq!(test_target, "gpt_live_public_e2e");
                assert_eq!(test_name, expected_test_name);
                assert_eq!(features, &["openai-live-e2e"]);
                assert!(!all_features);
            }
            _ => panic!("S{id} must use the existing public Live test binary"),
        }
    }

    #[test]
    fn smoke_scheduler_classifies_high_pressure_specs() {
        assert_eq!(
            smoke_runtime_class(suite_spec("mob-flow-runtime").unwrap()),
            SmokeRuntimeClass::MobSuite
        );
        assert_eq!(
            smoke_runtime_class(scenario_spec(81).unwrap()),
            SmokeRuntimeClass::Media
        );
        assert_eq!(
            smoke_runtime_class(scenario_spec(48).unwrap()),
            SmokeRuntimeClass::Browser
        );
        assert_eq!(
            smoke_runtime_class(suite_spec("rpc-dynamic-tool-pickup").unwrap()),
            SmokeRuntimeClass::Standard
        );
    }

    #[test]
    fn smoke_scheduler_prioritizes_long_runtime_specs() {
        let mut selected = vec![
            super::SelectedSpec {
                spec: scenario_spec(16).unwrap(),
                suite: None,
            },
            super::SelectedSpec {
                spec: scenario_spec(86).unwrap(),
                suite: None,
            },
            super::SelectedSpec {
                spec: scenario_spec(73).unwrap(),
                suite: None,
            },
        ];
        order_smoke_specs_for_runtime(&mut selected);
        assert_eq!(selected[0].spec.id, Some(73));
        assert_eq!(selected[1].spec.id, Some(86));
        assert_eq!(selected[2].spec.id, Some(16));
    }

    #[tokio::test]
    async fn class_limited_specs_do_not_occupy_global_slots_while_waiting() {
        let scheduler = Arc::new(SmokeScheduler {
            jobs: 1,
            media_jobs: 0,
            mob_suite_jobs: 1,
            global: Arc::new(Semaphore::new(1)),
            media: Arc::new(Semaphore::new(0)),
            mob_suite: Arc::new(Semaphore::new(1)),
        });
        let blocked_media = {
            let scheduler = Arc::clone(&scheduler);
            tokio::spawn(async move { scheduler.acquire(scenario_spec(73).unwrap()).await })
        };

        tokio::task::yield_now().await;

        let standard = timeout(
            Duration::from_millis(100),
            scheduler.acquire(scenario_spec(16).unwrap()),
        )
        .await
        .expect("standard spec should not wait behind a media class backlog")
        .expect("standard spec should acquire scheduler permits");
        drop(standard);
        blocked_media.abort();
    }

    #[test]
    fn single_scenario_plan_avoids_unrelated_service_bins() {
        let plan = plan_for_selection(&E2eSelection::Scenario(73)).unwrap();
        let rust_bins = plan
            .requirements
            .iter()
            .filter_map(|requirement| match requirement {
                ArtifactRequirement::RustBin(requirement) => Some(requirement.bin.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(rust_bins, vec!["rkat"]);
        assert!(plan.requirements.iter().any(|requirement| matches!(
            requirement,
            ArtifactRequirement::RustTest(requirement)
                if requirement.package == "rkat"
                    && requirement.test_target == "live_smoke_cli"
        )));
    }

    #[test]
    fn manifest_parses_stable_rust_artifact_keys() {
        let manifest = ArtifactManifest::from_json_str(
            r#"{
              "rust_bins": {
                "rkat-rpc": "/tmp/rkat-rpc"
              },
              "rust_tests": {
                "meerkat-integration-tests:smoke_shared_realm": "/tmp/smoke_shared_realm"
              }
            }"#,
        )
        .unwrap();
        assert_eq!(
            manifest.rust_bins["rkat-rpc"],
            PathBuf::from("/tmp/rkat-rpc")
        );
        assert_eq!(
            manifest.rust_tests["meerkat-integration-tests:smoke_shared_realm"],
            PathBuf::from("/tmp/smoke_shared_realm")
        );
    }

    #[test]
    fn command_generation_switches_cargo_test_to_prebuilt_executable() {
        let spec = scenario_spec(73).unwrap();
        let manifest = ArtifactManifest::from_json_str(
            r#"{
              "rust_bins": {
                "rkat": "/tmp/rkat"
              },
              "rust_tests": {
                "rkat:live_smoke_cli": "/tmp/live_smoke_cli"
              }
            }"#,
        )
        .unwrap();

        let cargo = build_commands_for_mode(spec, ExecutionMode::Cargo, None).unwrap();
        assert_eq!(cargo.command[0], "cargo");
        assert!(cargo.command.contains(&"test".to_string()));

        let prebuilt =
            build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&manifest)).unwrap();
        assert_eq!(
            prebuilt.command,
            vec![
                "/tmp/live_smoke_cli",
                "e2e_scenario_73_cli_generate_image_openai_default",
                "--ignored",
                "--nocapture"
            ]
        );
        assert!(
            prebuilt
                .pre_commands
                .iter()
                .all(|command| command.first().map(String::as_str) != Some("cargo"))
        );
    }

    #[test]
    fn operational_smoke_suites_select_their_fixture_and_required_binaries() {
        let manifest = ArtifactManifest::from_json_str(
            r#"{"rust_tests":{"meerkat-integration-tests:smoke_shared_realm":"/fixtures/shared_realm"},"rust_bins":{"rkat-rpc":"/fixtures/rkat-rpc"}}"#,
        ).unwrap();
        for (suite, fixture, binaries) in [
            (
                "work-order-evidence-and-register",
                "e2e_smoke_work_order_evidence_and_register",
                &[][..],
            ),
            (
                "instruction-edit-fresh-run",
                "e2e_smoke_instruction_edit_fresh_run",
                &["rkat-rpc"][..],
            ),
        ] {
            let selection = E2eSelection::Suite(suite.to_owned());
            assert_eq!(
                smoke_test_filter_for_selection(&selection)
                    .unwrap()
                    .as_deref(),
                Some(fixture)
            );
            let plan = plan_for_selection(&selection).unwrap();
            assert_eq!(plan.specs.len(), 1);
            let required_bins = plan
                .requirements
                .iter()
                .filter_map(|r| match r {
                    ArtifactRequirement::RustBin(bin) => Some(bin.bin.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(required_bins, binaries);
            let spec = suite_spec(suite).unwrap();
            assert!(spec.required_env.is_empty());
            let native = build_commands_for_mode(spec, ExecutionMode::Cargo, None).unwrap();
            assert!(
                native
                    .command
                    .windows(3)
                    .any(|args| args == ["--test", "smoke_shared_realm", fixture])
            );
            let prebuilt =
                build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&manifest)).unwrap();
            assert_eq!(
                prebuilt.command,
                [
                    "/fixtures/shared_realm",
                    fixture,
                    "--ignored",
                    "--nocapture"
                ]
            );
            assert!(prebuilt.pre_commands.is_empty());
        }
    }

    #[test]
    fn model_fallback_suites_map_exact_native_and_prebuilt_fixtures() {
        let manifest = ArtifactManifest::from_json_str(
            r#"{"rust_tests":{"meerkat-integration-tests:smoke_model_fallback":"/tmp/smoke_model_fallback"}}"#,
        ).unwrap();
        for (suite, fixture) in [
            ("model-fallback-boundaries", "model_fallback_boundaries"),
            ("model-fallback-context", "model_fallback_context"),
        ] {
            let spec = suite_spec(suite).unwrap();
            assert!(spec.required_env.is_empty());
            assert_eq!(spec.timeout_secs, 900);
            let native = build_commands_for_mode(spec, ExecutionMode::Cargo, None).unwrap();
            assert!(
                native
                    .command
                    .windows(2)
                    .any(|pair| pair == ["--test", "smoke_model_fallback"])
            );
            assert!(native.command.iter().any(|value| value == fixture));
            let prebuilt =
                build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&manifest)).unwrap();
            assert_eq!(
                prebuilt.command,
                [
                    "/tmp/smoke_model_fallback",
                    fixture,
                    "--ignored",
                    "--nocapture"
                ]
            );
        }
        assert_eq!(
            super::bazel_rust_test_relative("meerkat-integration-tests:smoke_model_fallback")
                .unwrap(),
            "tests/integration/smoke_model_fallback_test"
        );
    }

    /// The browser workspace is materialized to the level its selected specs
    /// declare: the GPT Live peer verticals need the packages and Playwright
    /// only, the browser raw-session and mobpack specs also need the web SDK
    /// and its WASM runtime, and a lane selecting both builds the union.
    #[test]
    fn browser_node_build_materializes_only_the_declared_setup() {
        let browser = |plan: &E2ePlan| {
            plan.requirements
                .iter()
                .filter_map(|requirement| match requirement {
                    ArtifactRequirement::NodeBuild { cwd, setup }
                        if cwd == "tests/live_smoke/browser" =>
                    {
                        Some(*setup)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        for scenario in 97..=107 {
            let plan = plan_for_selection(&E2eSelection::Scenario(scenario)).unwrap();
            assert_eq!(browser(&plan), [NodeSetup::Packages], "scenario {scenario}");
        }
        for scenario in 45..=48 {
            let plan = plan_for_selection(&E2eSelection::Scenario(scenario)).unwrap();
            assert_eq!(
                browser(&plan),
                [NodeSetup::WebRuntime],
                "scenario {scenario}"
            );
        }
        let lane = plan_for_selection(&E2eSelection::Lane(Lane::Smoke)).unwrap();
        assert_eq!(browser(&lane), [NodeSetup::WebRuntime]);
    }

    #[test]
    fn prebuilt_node_specs_do_not_repeat_setup_precommands() {
        let spec = scenario_spec(44).unwrap();
        let manifest = ArtifactManifest::from_json_str(
            r#"{
              "rust_bins": {
                "rkat-rpc": "/tmp/rkat-rpc"
              },
              "rust_tests": {}
            }"#,
        )
        .unwrap();

        let prebuilt =
            build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&manifest)).unwrap();
        assert!(
            prebuilt.pre_commands.is_empty(),
            "node setup should move to materialization in prebuilt mode: {:?}",
            prebuilt.pre_commands
        );
    }
    // Proposed E1-only registration. This does not register the full E story.
    #[test]
    fn adr_e1_registration_selects_exact_native_sibling_control() {
        const SUITE: &str = "adr-infrastructure-policy-control";
        const WRAPPER: &str = "e2e_smoke_adr_infrastructure_policy_control";
        const INNER: &str = "e1_policy_control::adr_e1_policy_control_same_batch_native_run";
        let spec = suite_spec(SUITE).expect("E1-only suite must be registered");
        assert_eq!(spec.lane, Lane::Smoke);
        assert_eq!(spec.timeout_secs, 900);
        assert!(
            spec.required_env.is_empty(),
            "scripted E1 needs no provider secret"
        );
        assert!(
            spec.pre_commands.is_empty(),
            "E1 body must not build artifacts"
        );
        assert!(spec.cargo_bin_env.is_empty());
        assert!(matches!(
            spec.command,
            CommandSpec::Raw {
                output_policy: OutputPolicy::CargoTest,
                ..
            }
        ));
        assert_eq!(
            smoke_test_filter_for_selection(&E2eSelection::Suite(SUITE.into())).unwrap(),
            Some(WRAPPER.into()),
        );
        let suite_plan = plan_for_selection(&E2eSelection::Suite(SUITE.into())).unwrap();
        let wrapper_plan = plan_for_selection(&E2eSelection::SmokeTest(WRAPPER.into())).unwrap();
        assert_eq!(suite_plan, wrapper_plan);
        assert_eq!(suite_plan.specs.len(), 1);
        assert_eq!(suite_plan.requirements.len(), 1);
        assert!(
            matches!(&suite_plan.requirements[0], ArtifactRequirement::RustTest(requirement)
                if requirement.package == "meerkat-authorization"
                    && requirement.test_target == "native_governed_loop"
                    && requirement.features.is_empty()
                    && !requirement.all_features)
        );
        let cargo = build_commands_for_mode(spec, ExecutionMode::Cargo, None).unwrap();
        assert_eq!(
            cargo.command,
            [
                "cargo",
                "test",
                "-p",
                "meerkat-authorization",
                "--features",
                "transition-exclusivity-checks,workspace-tests",
                "--test",
                "native_governed_loop",
                INNER,
                "--",
                "--exact",
                "--nocapture",
            ]
        );
    }

    #[test]
    fn adr_e1_registration_requires_exact_prebuilt_artifact() {
        let spec = suite_spec("adr-infrastructure-policy-control")
            .expect("E1-only suite must be registered");
        let empty = ArtifactManifest::default();
        assert!(build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&empty)).is_err());
        let manifest = ArtifactManifest::from_json_str(
                r#"{"rust_tests":{"meerkat-authorization:native_governed_loop":"/tmp/native_governed_loop"}}"#,
            ).unwrap();
        let prebuilt =
            build_commands_for_mode(spec, ExecutionMode::Prebuilt, Some(&manifest)).unwrap();
        assert!(prebuilt.pre_commands.is_empty());
        assert_eq!(
            prebuilt.command,
            [
                "/tmp/native_governed_loop",
                "e1_policy_control::adr_e1_policy_control_same_batch_native_run",
                "--exact",
                "--nocapture",
            ]
        );
        assert_eq!(
            super::bazel_rust_test_relative("meerkat-authorization:native_governed_loop").unwrap(),
            "crates/meerkat-authorization/native_governed_loop_test",
        );
    }

    #[test]
    fn adr_e1_runner_requires_a_nonzero_inner_test_result() {
        for output in [
            "running 0 tests\ntest result: ok. 0 passed; 0 failed; 1 ignored;",
            "running 1 test\ntest result: ok. 0 passed; 0 failed; 1 ignored;",
            "e2e lane done: E1",
        ] {
            assert!(
                super::analyze_success_output(super::OutputPolicy::CargoTest, output).is_some()
            );
        }
        let actual_shape = concat!(
            "running 1 test\n",
            "test adr_e1_policy_control_same_batch_native_run ... ok\n",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 3 filtered out;\n",
        );
        assert!(
            super::analyze_success_output(super::OutputPolicy::CargoTest, actual_shape).is_none()
        );
        // This only tests the existing nonzero-count gate. Exit status,
        // exact selected name, checkpoint evidence, and native correctness
        // require their separate runner/fixture checks.
    }
}
