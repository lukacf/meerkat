#![allow(clippy::expect_used, clippy::panic, clippy::disallowed_methods)]

//! Pinning tests for the CI workflow contract.
//!
//! Pull-request CI (ci.yml) uses Cargo. Only qualified Builder release PRs
//! can move selected jobs onto the project pool. The lanes
//! are selected from the changed paths by scripts/ci-cargo-lanes.mjs, which
//! fails closed, and the aggregate "CI gate" enforces, on pull requests, a
//! 1080-second lane execution budget and a 1200-second push-to-terminal
//! runaway ceiling, runner queue excluded. Nightly owns the full workspace test lanes, the
//! dense Mob topology stress, bounded TLC, and the whole BuildBuddy/Bazel
//! graph; the release workflow re-runs that graph on the tag. The full
//! GitHub-hosted Cargo workflow (cargo.yml) remains a diagnostic fallback.
//! These tests ratchet the load-bearing invariants: the typed governance
//! gates (rmat-audit set) bind the diagnostic and nightly lanes, the
//! fail-closed lane selection stays on the PR hot path, and BuildBuddy is
//! never called from PR CI.

use std::path::{Path, PathBuf};

fn repository_root() -> PathBuf {
    let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    root.pop();
    root.pop();
    root
}

fn repository_path(path: &str) -> PathBuf {
    repository_root().join(path)
}

fn workflow_yml_path(name: &str) -> PathBuf {
    let mut path = repository_path(".github/workflows");
    path.push(name);
    path
}

/// The YAML rules the frontmatter parser uses (meerkat-skills): YAML 1.2
/// booleans, so the bare `on:` key is the string "on"; `<<` an ordinary key;
/// duplicate keys and unknown tags refused.
fn workflow_yaml_options() -> serde_saphyr::Options {
    let mut options = serde_saphyr::Options::default();
    options.strict_booleans = true;
    options.merge_keys = serde_saphyr::MergeKeyPolicy::AsOrdinary;
    options.duplicate_keys = serde_saphyr::DuplicateKeyPolicy::Error;
    options.reject_unsupported_tags = true;
    options.non_finite_float_policy = serde_saphyr::NonFiniteFloatPolicy::PassThrough;
    options
}

fn read_workflow(path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_saphyr::from_str_with_options(&text, workflow_yaml_options())
        .unwrap_or_else(|e| panic!("cannot parse {} as YAML: {e}", path.display()))
}

fn check_live_gate_phase_budgets(job: &serde_json::Value) -> Result<(), String> {
    let steps = job["steps"].as_array().ok_or("missing live gate steps")?;
    let phase = |id: &str| {
        steps
            .iter()
            .position(|step| step["id"] == id)
            .ok_or_else(|| format!("missing live gate phase {id}"))
    };
    let build_index = phase("build")?;
    let report_index = phase("build_report")?;
    let scenario_index = phase("scenarios")?;
    if !(build_index < report_index && report_index < scenario_index) {
        return Err("build, unfinished-build report and scenarios must run in order".into());
    }
    let build = &steps[build_index];
    let report = &steps[report_index];
    let scenarios = &steps[scenario_index];
    if job["timeout-minutes"] != 300
        || build["timeout-minutes"] != 180
        || scenarios["timeout-minutes"] != 90
    {
        return Err("reserve 180 build + 90 scenario + 30 setup/report minutes".into());
    }
    for step in [build, scenarios] {
        if !step["continue-on-error"].is_null()
            || step["env"]["BUILDBUDDY_OUTPUT_BASE"] != "${{ runner.temp }}/live-gate-bazel"
            || !step["env"]["BUILDBUDDY_OUTPUT_LANE"].is_null()
            || !step["env"]["BUILDBUDDY_BAZEL_CONFIG"].is_null()
        {
            return Err("a phase must not mask failure or override the shared action graph".into());
        }
    }
    if !build["env"]["OPENAI_API_KEY"].is_null() || !job["env"]["OPENAI_API_KEY"].is_null() {
        return Err("provider credentials belong only to the scenario phase".into());
    }
    if build["if"] != "steps.classify.outputs.live == 'true'"
        || scenarios["if"]
            != "steps.classify.outputs.live == 'true' && steps.build.outcome == 'success'"
        || report["if"]
            != "always() && steps.classify.outputs.live == 'true' && steps.build.outcome != 'success'"
    {
        return Err(
            "only a successful build admits scenarios; all unfinished builds get a report".into(),
        );
    }
    let build_run = build["run"].as_str().ok_or("missing build command")?;
    let scenario_run = scenarios["run"]
        .as_str()
        .ok_or("missing scenario command")?;
    let cohort = "for scenario in 97 98 99 100 101 102 103 104 105 106 107; do";
    if !build_run.contains(cohort)
        || !scenario_run.contains(cohort)
        || !build_run.contains("scripts/buildbuddy-dev e2e-smoke-turbo-s-build \"${targets[@]}\"")
        || !build_run.contains("exit \"$build_exit\"")
        || build_run.contains("live-gate-verdict")
    {
        return Err(
            "prebuild the exact scenario cohort and retain a separate build outcome".into(),
        );
    }
    let invocation = scenario_run
        .lines()
        .find(|line| line.contains("scripts/buildbuddy-dev "))
        .ok_or("missing scenario invocation")?;
    if !invocation.contains("e2e-smoke-turbo-s \"${targets[@]}\" --check_up_to_date")
        || invocation.contains("--nobuild")
        || invocation.contains("--check_tests_up_to_date")
    {
        return Err(
            "the scenario phase must execute tests while refusing non-test build actions".into(),
        );
    }
    let report_run = report["run"].as_str().ok_or("missing build report")?;
    if !report_run.contains("BUILD NOT FINISHED")
        || !report_run.contains("scenarios NOT RUN; no scenario verdict")
        || !report_run.contains("$GITHUB_STEP_SUMMARY")
    {
        return Err("an unfinished build must be reported without a scenario verdict".into());
    }
    Ok(())
}

#[test]
fn live_gate_has_separate_build_and_scenario_budgets() {
    let workflow = read_workflow(&workflow_yml_path("live-gate.yml"));
    check_live_gate_phase_budgets(&workflow["jobs"]["live-gate"])
        .expect("Live gate must reserve its full scenario budget after the build");
}

#[test]
fn live_gate_budget_contract_rejects_broken_handoffs() {
    let workflow = read_workflow(&workflow_yml_path("live-gate.yml"));
    let original = &workflow["jobs"]["live-gate"];
    check_live_gate_phase_budgets(original).expect("valid baseline");
    for (phase, field, value) in [
        ("build", "timeout-minutes", serde_json::json!(90)),
        ("scenarios", "timeout-minutes", serde_json::Value::Null),
        ("build", "continue-on-error", serde_json::json!(true)),
        ("scenarios", "if", serde_json::json!("always()")),
        ("build_report", "if", serde_json::json!("success()")),
        (
            "build",
            "env",
            serde_json::json!({"OPENAI_API_KEY": "secret"}),
        ),
        (
            "scenarios",
            "env",
            serde_json::json!({"BUILDBUDDY_OUTPUT_BASE": "other"}),
        ),
        (
            "scenarios",
            "run",
            serde_json::json!("scripts/buildbuddy-dev e2e-smoke-turbo-s --nobuild"),
        ),
    ] {
        let mut mutant = original.clone();
        let step = mutant["steps"]
            .as_array_mut()
            .expect("steps")
            .iter_mut()
            .find(|step| step["id"] == phase)
            .expect("phase");
        step[field] = value;
        assert!(
            check_live_gate_phase_budgets(&mutant).is_err(),
            "accepted broken {phase}.{field}"
        );
    }
    let mut mutant = original.clone();
    mutant["timeout-minutes"] = serde_json::json!(90);
    assert!(check_live_gate_phase_budgets(&mutant).is_err());
}

fn check_exclusivity_step_environments(job: &serde_json::Value) -> Result<(), String> {
    let steps = job["steps"].as_array().ok_or("missing exclusivity steps")?;
    let expected = serde_json::json!({
        "JAVA_TOOL_OPTIONS": "${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}"
    });
    let mut checked = 0;
    for step in steps {
        let Some(run) = step["run"].as_str() else {
            continue;
        };
        // The Make sweep and standalone nextest controls inherit the same
        // matrix group and TLC opt-in. Only the main sweep additionally names
        // its per-run/per-attempt/per-group failed-input directory.
        if run != "make machine-verify-exclusivity"
            && !run.starts_with("./scripts/repo-cargo nextest run ")
        {
            continue;
        }
        checked += 1;
        let mut expected = expected.clone();
        if run == "make machine-verify-exclusivity" {
            expected["MEERKAT_GUARD_PREFIX_ARTIFACT_DIR"] =
                "${{ runner.temp }}/guard-prefix-failures-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.group }}".into();
        }
        if step["env"] != expected {
            return Err(format!(
                "exclusivity step {:?} must inherit the job environment with only the exact Java tmpdir and failed-input destination",
                step["name"]
            ));
        }
    }
    if checked == 0 {
        return Err("no exclusivity verification steps were checked".to_owned());
    }
    Ok(())
}

#[test]
fn nightly_exclusivity_steps_preserve_the_job_environment() {
    let workflow = read_workflow(&workflow_yml_path("nightly.yml"));
    check_exclusivity_step_environments(&workflow["jobs"]["machine-verify-exclusivity"])
        .expect("verification steps must inherit group selection and the TLC opt-in");
}

#[test]
fn exclusivity_environment_contract_rejects_group_and_tlc_overrides() {
    let fixture = serde_json::json!({
        "steps": [
            {
                "name": "Companion sweep",
                "run": "make machine-verify-exclusivity",
                "env": {
                    "JAVA_TOOL_OPTIONS": "${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}",
                    "MEERKAT_GUARD_PREFIX_ARTIFACT_DIR": "${{ runner.temp }}/guard-prefix-failures-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.group }}"
                }
            },
            {
                "name": "Standalone witness controls",
                "run": "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib witness_controls --no-tests=fail --test-threads=1",
                "env": {"JAVA_TOOL_OPTIONS": "${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}"}
            }
        ]
    });
    check_exclusivity_step_environments(&fixture).expect("ordinary verification steps");
    for step in 0..2 {
        for (variable, value) in [
            ("MACHINE_EXCLUSIVITY_GROUP", "mob"),
            ("MEERKAT_EXCLUSIVITY_TLC", "0"),
            ("MEERKAT_GUARD_PREFIX_ARTIFACT_DIR", "/tmp/shared-unscoped"),
        ] {
            let mut mutated = fixture.clone();
            mutated["steps"][step]["env"][variable] = value.into();
            assert!(
                check_exclusivity_step_environments(&mutated).is_err(),
                "step {step} must not override {variable}"
            );
        }
    }
    assert!(check_exclusivity_step_environments(&serde_json::json!({"steps": []})).is_err());
}

/// Every step's `run` body and `uses:` reference, for content checks that do
/// not depend on how a YAML emitter would render the job.
fn job_step_text(job: &serde_json::Map<String, serde_json::Value>) -> String {
    job.get("steps")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|step| {
            let run = step
                .get("run")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let uses = step
                .get("uses")
                .and_then(serde_json::Value::as_str)
                .map(|uses| format!("uses: {uses}"));
            run.into_iter().chain(uses)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn job_names(doc: &serde_json::Value, path: &Path) -> Vec<String> {
    let jobs = doc
        .get("jobs")
        .and_then(|j| j.as_object())
        .unwrap_or_else(|| panic!("{} must have a jobs mapping", path.display()));
    let mut defined: Vec<String> = jobs.keys().cloned().collect();
    defined.sort_unstable();
    defined
}

#[test]
fn ci_runs_fail_closed_cargo_lanes_on_hosted_runners() {
    let ci_yml = workflow_yml_path("ci.yml");
    let ci = std::fs::read_to_string(&ci_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", ci_yml.display()));
    let doc = read_workflow(&ci_yml);

    assert_eq!(
        job_names(&doc, &ci_yml),
        vec![
            "bazel-graph",
            "changes",
            "ci-lanes-selftest",
            "clippy",
            "clippy-rest",
            "closure-check",
            "closure-tests",
            "closure-tests-rest",
            "connect-checks",
            "example-web",
            "feature-check",
            "feature-check-rest",
            "fmt-governance",
            "gate",
            "governance-docs-gate",
            "governance-gates",
            "governed-jsonl",
            "integration",
            "main-unit",
            "main-unit-archive-build",
            "main-unit-archive-run",
            "main-unit-rest",
            "mcp-confinement-positive",
            "path-classifier-selftest",
            "published-floor",
            "ratchets",
            "rustdoc",
            "sdk-host",
            "stagger",
            "tlc-audits",
            "tlc-lane-selftest",
            "unit",
            "wasm-check",
            "wasm-timers",
        ],
        "{} should expose the changed-path Cargo lanes and the aggregating gate",
        ci_yml.display(),
    );
    assert!(
        ci.contains("scripts/ci-cargo-lanes.mjs"),
        "CI must select its lanes through the fail-closed changed-path classifier"
    );
    // The example browser installer probes the runner it already has, before
    // and after installing system dependencies. Neither probe selects a runner.
    let web = &doc["jobs"]["example-web"];
    // Pin the complete selector, including each original fallback. All other
    // jobs must stay outside the paired release route.
    let pooled = [
        "tlc-audits",
        "clippy",
        "clippy-rest",
        "unit",
        "integration",
        "feature-check",
        "feature-check-rest",
        "wasm-check",
        "example-web",
    ];
    let condition = r#"github.event_name == 'pull_request' && github.run_attempt == 1 && github.triggering_actor == 'meerkat-builder[bot]' && needs.changes.outputs.release_pr == 'true' && fromJSON('["self-hosted","meerkat-gcp"]')"#;
    for (job, spec) in doc["jobs"].as_object().expect("jobs") {
        let runner = spec["runs-on"].as_str().expect("runner expression");
        if !pooled.contains(&job.as_str()) {
            assert!(!runner.contains("release_pr"), "{job} has no pool route");
            continue;
        }
        let fallback = match job.as_str() {
            "unit" => {
                r#"github.event_name != 'pull_request' && vars.MEERKAT_CI_PUSH_RUNNER != '' && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '"ubuntu-24.04"') || (contains(matrix.packages, '-p meerkat-meta') && fromJSON(vars.MEERKAT_CI_META_UNIT_RUNNER || '"ubuntu-24.04"') || 'ubuntu-24.04')"#
            }
            "wasm-check" => "'ubuntu-24.04'",
            _ => {
                r#"github.event_name != 'pull_request' && fromJSON(vars.MEERKAT_CI_PUSH_RUNNER || '"ubuntu-24.04"') || 'ubuntu-24.04'"#
            }
        };
        assert_eq!(
            runner,
            format!("${{{{ {condition} || {fallback} }}}}"),
            "unexpected {job} route"
        );
    }
    let eligibility = doc["jobs"]["changes"]["steps"]
        .as_array()
        .expect("changes steps")
        .iter()
        .find(|step| step["id"] == "release_pool")
        .expect("paired release check");
    let guard = "${{ github.event_name == 'pull_request' && github.run_attempt == 1 && github.actor_id == '364880095' && github.event.sender.id == 364880095 }}";
    assert_eq!(eligibility["if"], guard);
    assert!(
        eligibility["run"]
            .as_str()
            .expect("check script")
            .contains("git show HEAD^1:scripts/ci-release-pr-runner.py")
    );
    assert!(
        !ci.replacen(guard, "", 1).contains("github.actor"),
        "actor check outside release classifier"
    );
    let install = web["steps"]
        .as_array()
        .expect("example-web steps")
        .iter()
        .find(|step| step["name"] == "Install Playwright Chromium")
        .and_then(|step| step["run"].as_str())
        .expect("Chromium install script");
    let probes = install
        .lines()
        .filter(|line| line.trim() == r#"if [[ "${RUNNER_ENVIRONMENT:-}" == self-hosted ]]; then"#)
        .count();
    assert_eq!(probes, 2, "check Chromium before and after fallback");
    let labels = r#"if "self-hosted" in labels:
                      runner = "meerkat-gcp" if "meerkat-gcp" in labels else "self-hosted""#;
    assert!(
        ci.contains(labels),
        "queue timing must classify actual runner labels"
    );
    assert_eq!(
        ci.to_ascii_lowercase().matches("self-hosted").count(),
        probes + pooled.len() + labels.matches("self-hosted").count(),
        "unexpected self-hosted reference outside pool jobs, browser probes and timing"
    );
    for forbidden in [
        "uses: ./.github/workflows/buildbuddy.yml",
        "uses: ./.github/workflows/cargo.yml",
        "uses: ./.github/workflows/mob-dense-topology.yml",
        "buildbuddy",
    ] {
        assert!(
            !ci.to_lowercase().contains(forbidden),
            "PR CI must stay Cargo-only; found `{forbidden}`"
        );
    }
    // The ripgrep tombstone scans run on every pull request, with ripgrep
    // installed first: each scan refuses to run without it.
    for gate in [
        "make legacy-surface-gate",
        "make session-control-gate",
        "make deprecated-backend-gate",
    ] {
        assert!(ci.contains(gate), "PR CI must run `{gate}`");
    }
    // The step calls the installer, which takes the pinned ripgrep release
    // and runs `rg --version`; the Ubuntu package is the installer's own
    // fallback, never a workflow step's only source again.
    assert!(
        ci.contains("run: scripts/install-ripgrep.sh")
            && !ci.contains("apt-get install -y ripgrep"),
        "PR CI installs ripgrep through scripts/install-ripgrep.sh, which proves it is on PATH before the tombstone scans"
    );
    assert!(ci.contains("name: Enforce lane execution budget"));
    // The budget measures what the code controls: lane execution (started to
    // completed) plus the classification it waits for. Runner queue wait is a
    // warning, and a generous push-to-terminal ceiling still fails a stuck CI.
    // The owner's cap is 20 minutes from the start of the pre-push hook to a
    // green gate, and the hook takes about a minute.
    assert!(
        ci.contains("CI_MAX_EXEC_SECONDS: \"1080\""),
        "the lane execution budget is 1080 seconds"
    );
    assert!(
        ci.contains("CI_MAX_TERMINAL_SECONDS: \"1200\""),
        "the push-to-terminal runaway ceiling is 1200 seconds"
    );
    assert!(
        ci.contains("title=CI runner queue wait") && ci.contains("budget_verdict="),
        "runner queue wait is reported as a typed warning, not budgeted"
    );
    assert!(
        !ci.contains("CI_MAX_SECONDS:"),
        "no single push-to-terminal budget that charges runner queue to the code"
    );
    // Each lane is timed from the start of the attempt it ran in: a re-run
    // lane gets a fresh clock, a carried-over lane keeps its own attempt's
    // clock, so re-running only the gate cannot launder an overrun. The run's
    // fixed created_at would make every re-run fail.
    assert!(
        ci.contains("/attempts/{n}\"") && ci.contains("run_started_at"),
        "the budget reads each attempt's start"
    );
    assert!(
        !ci.contains("--jq .created_at"),
        "the budget must not measure from the run's fixed creation time"
    );
    assert!(
        ci.contains("slowest lane"),
        "the budget reports the slowest lane"
    );
    assert!(
        ci.contains("format('pr-{0}', github.event.pull_request.number)"),
        "one concurrency group per pull request"
    );
    // A newer main commit supersedes an older commit's first attempt, but a
    // release commit, every re-run attempt and a dispatch keep one group per
    // commit and are never cancelled: the release workflow needs a
    // successful exact-main run on the release commit.
    assert!(
        ci.contains("format('main-{0}-superseded', github.ref_name)"),
        "first attempts of main pushes share a superseding group"
    );
    assert!(
        ci.contains("format('main-{0}-{1}', github.ref_name, github.sha)"),
        "release commits, re-runs and dispatches keep one group per commit"
    );
    // Release integration branches are never superseded either: every merge
    // there needs its own completed verdict.
    let supersedable = "github.event_name == 'push' && github.run_attempt == 1 && !contains(github.event.head_commit.message, 'chore: release v') && !startsWith(github.ref, 'refs/heads/release/')";
    assert_eq!(
        ci.matches(supersedable).count(),
        2,
        "the superseding group and its cancel-in-progress use the same condition, \
         both exempting release/** pushes"
    );

    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("ci workflow jobs mapping");
    let gate = jobs
        .get("gate")
        .and_then(serde_json::Value::as_object)
        .expect("gate job");
    assert_eq!(
        gate.get("name").and_then(serde_json::Value::as_str),
        Some("CI gate"),
        "branch protection requires the exact context name `CI gate`"
    );
    assert_eq!(
        gate.get("if").and_then(serde_json::Value::as_str),
        Some("${{ !cancelled() }}"),
        "a superseded run must surface as cancelled, not as a failed CI gate"
    );
    let gate_needs: Vec<&str> = gate
        .get("needs")
        .and_then(serde_json::Value::as_array)
        .expect("gate needs list")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    for lane in [
        "changes",
        "fmt-governance",
        "ci-lanes-selftest",
        "path-classifier-selftest",
        "tlc-lane-selftest",
        "ratchets",
        "governance-gates",
        "tlc-audits",
        "clippy",
        "unit",
        "integration",
        "closure-tests",
        "governed-jsonl",
        "main-unit",
        "main-unit-archive-build",
        "main-unit-archive-run",
        "closure-check",
        "rustdoc",
        "wasm-check",
        "sdk-host",
        "example-web",
        "wasm-timers",
        "bazel-graph",
    ] {
        assert!(gate_needs.contains(&lane), "the CI gate must bind `{lane}`");
    }
    // Fail closed: a build-relevant change must have run clippy, unit, and
    // the closure check; a classifier error or an empty plan fails the gate.
    for contract in [
        "require_success \"Change classification\"",
        "require_ran \"Bounded TLC audits\"",
        "require_ran \"Typed governance gates\"",
        "require_ran \"Clippy\"",
        "require_ran \"Unit tests\"",
        "require_ran \"Main unit tests\"",
        "require_ran \"Closure check\"",
        "require_ran \"Bazel graph check\"",
        "require_ran \"Example web suites\"",
        "require_ran \"WASM timer ownership\"",
        "require_ran \"Integration tests\"",
        "require_ran \"Closure tests\"",
        "require_ran \"Governed JSONL\"",
        // Every tests/*.rs binary of an integration suite, unless the suite
        // names its targets (the gpt-live replay suite runs one).
        "test_flags=(--test '*')",
        "\"${test_flags[@]}\" --profile ci-pr",
        // The pre-push hook's cargo-test coverage for the test scope: every
        // row lists exactly its planned binaries before it runs them.
        "closure_test_matrix",
        "node scripts/ci-verify-row-binaries.mjs",
        "\"${test_flags[@]}\" --profile \"${PROFILE}\" \"${filter_args[@]}\"",
        "a build-relevant change produced no lanes",
        "neither a unit lane nor a deferred package list",
        "unit tests deferred to the push-to-main run",
    ] {
        assert!(ci.contains(contract), "CI gate must enforce `{contract}`");
    }
    for lane in [
        "--no-deps ${TARGETS} --all-features -- -D warnings",
        "\"--all-targets\"|\"--lib\"|\"--bins\"|\"--lib --bins\") ;;",
        "nextest run ${PACKAGES} ${TARGETS} --profile ci-pr",
        "\"--lib\"|\"--bins\"|\"--lib --bins\") ;;",
        "unit_shard_matrix",
        "main_unit_shard_matrix",
        "CLOSURE_CHECK_TARGETS: lib",
        "--all-features",
        "make fmt-check",
        "make docs-check",
        "make semver-breaks-selftest",
        "make verify-version-parity",
        "make verify-lock-consistency",
        "make ci-lanes-selftest",
        "make path-classifier-selftest",
        "make tlc-lane-selftest",
        "make verify-schema-freshness",
        "make verify-sdk-codegen-freshness",
        "make machine-check-drift",
        "make wasm-check",
        "schema_version: 4",
        "validation_backend: \"github-hosted-cargo\"",
        "bazel query //...",
        "bazel build --nobuild //...",
        "hashFiles('MODULE.bazel.lock')",
        "npx playwright install --with-deps chromium",
        "MEERKAT_WEB_WASM_OPT: \"0\"",
        "npm run test:offline",
        "wasm-pack test --headless --chrome --release crates/meerkat-web-runtime --test browser_contract --test wasm_timers",
        "wasm-pack test --node --release crates/meerkat-web-runtime --test wasm_timers_node",
        "node --test tests/e2e_wasm_runtime.test.mjs tests/wasm_mob_comms.test.mjs",
        "npm run test:packed",
    ] {
        assert!(ci.contains(lane), "PR CI must run `{lane}`");
    }
    let fmt_governance = jobs
        .get("fmt-governance")
        .and_then(serde_json::Value::as_object)
        .expect("fmt-governance job");
    assert!(
        fmt_governance.get("if").is_none(),
        "docs-only changes must not skip the always-run format and governance lane"
    );
}

/// A pull request runs what fits the cap from the start of the pre-push hook
/// to a green CI gate and leaves the lanes that compile the meerkat-mob chain
/// or sweep the reverse-dependency closure to the push, whose CI must be
/// green before a release tag. The classifier is told the event, the
/// push-only lanes follow its flags, and the gate refuses a push plan that
/// left anything to a later push.
#[test]
fn pull_requests_leave_the_chain_and_closure_lanes_to_the_push() {
    let ci_yml = workflow_yml_path("ci.yml");
    let ci = std::fs::read_to_string(&ci_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", ci_yml.display()));
    let doc = read_workflow(&ci_yml);
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("ci workflow jobs mapping");
    let job_if = |job: &str| -> String {
        jobs.get(job)
            .and_then(|job| job.get("if"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    assert!(
        ci.contains("node scripts/ci-cargo-lanes.mjs --format github --event \"${EVENT_NAME}\""),
        "the change classification must plan for the event it runs in"
    );
    for (job, flag) in [
        ("closure-check", "closure_check"),
        ("rustdoc", "rustdoc"),
        ("mcp-confinement-positive", "mcp_confinement_positive"),
    ] {
        assert_eq!(
            job_if(job),
            format!("${{{{ needs.changes.outputs.{flag} == 'true' }}}}"),
            "{job} runs exactly when the plan selects it"
        );
    }
    assert_eq!(
        job_if("governed-jsonl"),
        "${{ !cancelled() && needs.changes.result == 'success' && needs.stagger.result == (github.event_name == 'pull_request' && 'skipped' || 'success') && (needs.changes.outputs.governed_jsonl == 'true') }}",
        "governed-jsonl follows its plan after the event's stagger decision"
    );
    // The rustdoc job runs one entry per row and leg of the plan's
    // rustdoc_matrix: Core's members with default features and with
    // --all-features, each product's packages the change reaches with
    // --all-features (the planner self-test pins each row's legs).
    assert_eq!(
        jobs.get("rustdoc")
            .and_then(|job| job.pointer("/strategy/matrix"))
            .and_then(serde_json::Value::as_str),
        Some("${{ fromJSON(needs.changes.outputs.rustdoc_matrix) }}"),
        "the rustdoc job runs every row and leg the plan names"
    );
    // Each of these lanes runs in two waves (long rows first): the job holds
    // the first wave, its -rest copy the rest.
    for (job, rows) in [
        ("closure-tests", "closure_test"),
        ("feature-check", "feature_check"),
    ] {
        assert!(
            job_if(job).contains(&format!("needs.changes.outputs.{rows}_first_count != '0'")),
            "{job} runs the first-wave rows the plan names"
        );
        assert!(
            job_if(&format!("{job}-rest"))
                .contains(&format!("needs.changes.outputs.{rows}_rest_count != '0'")),
            "{job}-rest runs the rest of the rows the plan names"
        );
    }
    // The push lints every target of every changed package, the chain heads
    // a pull request left to it included, and a Clippy failure is a red CI
    // gate: neither job (one per wave) nor its lint step may soft-fail.
    for name in ["clippy", "clippy-rest"] {
        let clippy = jobs
            .get(name)
            .and_then(serde_json::Value::as_object)
            .unwrap_or_else(|| panic!("{name} job"));
        assert!(
            clippy.get("continue-on-error").is_none(),
            "the {name} job never soft-fails"
        );
        let lint_step = clippy
            .get("steps")
            .and_then(serde_json::Value::as_array)
            .unwrap_or_else(|| panic!("{name} steps"))
            .iter()
            .find(|step| {
                step.get("run")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|run| run.contains("./scripts/repo-cargo clippy"))
            })
            .unwrap_or_else(|| panic!("the {name} lint step"));
        assert!(
            lint_step.get("continue-on-error").is_none(),
            "the {name} lint step never soft-fails"
        );
    }
    for contract in [
        "a push plan left lanes to a later push",
        "forbid_failure \"Closure check\" \"${CLOSURE_CHECK_RESULT}\"",
        "forbid_failure \"Rustdoc\" \"${RUSTDOC_RESULT}\"",
        // Every crate of the row (Core's members, or a product's packages)
        // documented with rustdoc's lints denied, once per leg.
        "RUSTDOCFLAGS: -Dwarnings",
        "RUSTDOC_FLAGS: ${{ matrix.flags }}",
        "default) ./scripts/repo-cargo doc \"${rustdoc_packages[@]}\" --no-deps --keep-going ;;",
        "all) ./scripts/repo-cargo doc \"${rustdoc_packages[@]}\" --no-deps --keep-going --all-features ;;",
        "forbid_failure \"Governed JSONL\" \"${GOVERNED_JSONL_RESULT}\"",
        "forbid_failure \"MCP confinement positive\" \"${MCP_CONFINEMENT_POSITIVE_RESULT}\"",
        "left to the push (main or release/**): ${DEFERRED_TO_PUSH}",
    ] {
        assert!(ci.contains(contract), "CI gate must enforce `{contract}`");
    }
}

/// A push to main diffs against the last main commit whose CI run completed
/// green with an attestation (scripts/ci-push-base.mjs, from HEAD's first
/// parent), and plans the whole workspace without one, so a superseded,
/// cancelled or failed main run never loses its changes' push-only lanes.
#[test]
fn main_pushes_diff_against_the_last_green_attested_main_commit() {
    let ci_yml = workflow_yml_path("ci.yml");
    let ci = std::fs::read_to_string(&ci_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", ci_yml.display()));
    for contract in [
        "decider=\"${RUNNER_TEMP}/push-base-tools/ci-push-plan-base.mjs\"",
        "if git show \"${BASE_SHA}:scripts/ci-push-plan-base.mjs\" > \"${decider}\" 2>/dev/null \\",
        "&& found_base=\"$(node \"${decider}\" --repository \"${GITHUB_REPOSITORY}\" --payload-base \"${BASE_SHA}\")\"; then",
        "--base \"${plan_base}\" --head HEAD \"${plan_args[@]}\"",
        "no qualifying green, attested main CI run before HEAD (reason above); planning the whole workspace.",
    ] {
        assert!(
            ci.contains(contract),
            "the change classification must carry `{contract}`"
        );
    }
    assert!(
        !ci.contains("--base \"${classification_base}\" --head HEAD \"${plan_args[@]}\""),
        "a push to main must not plan against its payload base"
    );
    assert!(
        !ci.contains("HEAD^1:scripts/ci-push-base.mjs"),
        "ci.yml must run the parent's finder only through scripts/ci-push-plan-base.mjs"
    );
    assert!(
        !ci.contains("node scripts/ci-push-plan-base.mjs"),
        "ci.yml must run the payload base's copy of the decider, never the pushed commit's"
    );
}

/// Only a release candidate runs the lanes of ci.yml and starts meta-ci.yml.
/// A change is a candidate when it changes one of two files: the version
/// stamp the release hook moves, or the one-line file a change edits to
/// declare its head a candidate. A push starts either workflow only when it
/// changes one of them (one paths filter), and so does a pull request for
/// meta-ci.yml. ci.yml starts on every pull request, so that the required
/// `CI gate` check reports by a job of its own, and its change
/// classification plans no lane for a pull request that changes neither file
/// (the planner's --candidate-only, which knows the same two files). What
/// the release workflows need of the candidate stays: the push still runs on
/// main and on release/**, and the gate still writes the exact-tree
/// attestation there. Dropping a path, the main branch, the planner's flag
/// or an attestation condition fails here; so does a paths filter on
/// ci.yml's pull request, which would leave the `CI gate` check without a
/// report (it is not the required check: that is `Builder check`).
#[test]
fn only_a_release_candidate_starts_ci_and_meta_ci() {
    let candidate_paths = ["artifacts/schemas/version.json", "ci/release-candidate"];
    for path in candidate_paths {
        assert!(
            repository_path(path).is_file(),
            "the trigger filter names {path}, which is no file of the repository"
        );
    }
    let declaration = std::fs::read_to_string(repository_path("ci/release-candidate"))
        .expect("read ci/release-candidate");
    assert!(
        declaration.ends_with('\n')
            && declaration.lines().count() == 1
            && !declaration.trim().is_empty(),
        "ci/release-candidate is one line: {declaration:?}"
    );

    for name in ["ci.yml", "meta-ci.yml"] {
        let path = workflow_yml_path(name);
        let doc = read_workflow(&path);
        // (Read as YAML 1.2, the bare `on` key is the string "on".)
        let triggers = doc
            .get("on")
            .and_then(serde_json::Value::as_object)
            .unwrap_or_else(|| panic!("{name} must have a triggers mapping"));
        let mut events: Vec<&str> = triggers.keys().map(String::as_str).collect();
        events.sort_unstable();
        assert_eq!(
            events,
            ["pull_request", "push", "workflow_dispatch"],
            "{name} starts on a candidate's pull request and push, and on a dispatch"
        );
        assert_eq!(
            triggers.get("push"),
            Some(&serde_json::json!({
                "branches": ["main", "release/**"],
                "paths": candidate_paths,
            })),
            "{name}: a push starts a run only on main or a release branch, and only \
             when it changes the version stamp or the candidate declaration"
        );
        let pull_request = if name == "ci.yml" {
            serde_json::json!({
                "types": ["opened", "synchronize", "reopened", "ready_for_review"],
            })
        } else {
            serde_json::json!({
                "types": ["opened", "synchronize", "reopened", "ready_for_review"],
                "paths": candidate_paths,
            })
        };
        assert_eq!(
            triggers.get("pull_request"),
            Some(&pull_request),
            "{name}: every pull request starts ci.yml (its `CI gate` must report), \
             and only one that changes the version stamp or the candidate declaration \
             starts meta-ci.yml"
        );
        assert_eq!(
            triggers.get("workflow_dispatch"),
            Some(&serde_json::json!({})),
            "{name}: a dispatch takes no input and no filter"
        );
    }

    // ci.yml plans no lane for a pull request that is no candidate: its
    // change classification passes the planner's flag, and the planner
    // judges by the same two files as the filters.
    let ci_yml = workflow_yml_path("ci.yml");
    let ci = std::fs::read_to_string(&ci_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", ci_yml.display()));
    assert!(
        ci.contains(
            "node scripts/ci-cargo-lanes.mjs --format github --event \"${EVENT_NAME}\" --candidate-only \\"
        ),
        "the change classification must pass --candidate-only to the planner"
    );
    let planner = std::fs::read_to_string(repository_path("scripts/ci-cargo-lanes.mjs"))
        .expect("read scripts/ci-cargo-lanes.mjs");
    assert!(
        planner.contains(
            "export const RELEASE_CANDIDATE_PATHS = [\"artifacts/schemas/version.json\", \"ci/release-candidate\"];"
        ),
        "the planner must judge a candidate by the two files of the trigger filters"
    );

    // The candidate's push on main (or its release branch) still writes the
    // exact-tree attestation a release tag requires.
    let doc = read_workflow(&ci_yml);
    let steps = doc
        .get("jobs")
        .and_then(|jobs| jobs.get("gate"))
        .and_then(|gate| gate.get("steps"))
        .and_then(serde_json::Value::as_array)
        .expect("the gate job's steps");
    let attested_push = "github.event_name == 'push' && (github.ref == 'refs/heads/main' || startsWith(github.ref, 'refs/heads/release/'))";
    for (step_name, condition) in [
        (
            "Checkout attested source tree",
            format!("${{{{ !cancelled() && {attested_push} }}}}"),
        ),
        (
            "Record each job's product",
            format!("${{{{ !cancelled() && {attested_push} }}}}"),
        ),
        (
            "Build exact-tree CI attestation",
            format!("${{{{ !cancelled() && {attested_push} }}}}"),
        ),
        (
            "Upload exact-tree CI attestation",
            format!(
                "${{{{ !cancelled() && steps.attestation.outcome == 'success' && {attested_push} }}}}"
            ),
        ),
    ] {
        let mut matching = steps
            .iter()
            .filter(|step| step.get("name").and_then(serde_json::Value::as_str) == Some(step_name));
        let step = matching
            .next()
            .unwrap_or_else(|| panic!("the gate has no step named `{step_name}`"));
        assert!(
            matching.next().is_none(),
            "the gate has one step named `{step_name}`"
        );
        assert_eq!(
            step.get("if").and_then(serde_json::Value::as_str),
            Some(condition.as_str()),
            "`{step_name}` runs on every push to main or a release branch that is not cancelled"
        );
    }
}

/// The workflow lint binds every run of ci.yml: the always-run Format +
/// governance job installs the pinned linter with the job's own token and
/// then runs `make workflow-lint`, neither step can be skipped or fail
/// without failing the job, and the gate requires the job. No pull request
/// runs nightly.yml, release.yml or another scheduled or dispatch-only
/// workflow, so this lint is what reads them before a merge: an expression
/// GitHub refuses (the `runner` context in a job-level `env`, say) otherwise
/// shows first as a run that does not start.
#[test]
fn ci_lints_the_workflow_files_on_every_run() {
    let ci_yml = workflow_yml_path("ci.yml");
    let ci = std::fs::read_to_string(&ci_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", ci_yml.display()));
    let doc = read_workflow(&ci_yml);
    let job = doc
        .pointer("/jobs/fmt-governance")
        .and_then(serde_json::Value::as_object)
        .expect("fmt-governance job");
    for key in ["if", "continue-on-error"] {
        assert!(
            job.get(key).is_none(),
            "the job that lints the workflow files runs, and counts, on every event; it has a job-level `{key}`"
        );
    }
    let steps = job
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .expect("fmt-governance steps");
    fn step_running<'a>(
        steps: &'a [serde_json::Value],
        command: &str,
    ) -> (usize, &'a serde_json::Value) {
        let mut matching = steps.iter().enumerate().filter(|(_, step)| {
            step.get("run")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|run| run.trim() == command)
        });
        let found = matching
            .next()
            .unwrap_or_else(|| panic!("fmt-governance has no step that runs `{command}`"));
        assert!(
            matching.next().is_none(),
            "fmt-governance has one step that runs `{command}`"
        );
        found
    }
    let (install_at, install) = step_running(steps, "scripts/install-actionlint.sh");
    let (lint_at, lint) = step_running(steps, "make workflow-lint");
    assert!(
        install_at < lint_at,
        "the pinned linter is installed before `make workflow-lint` runs"
    );
    assert_eq!(
        install
            .pointer("/env/GH_TOKEN")
            .and_then(serde_json::Value::as_str),
        Some("${{ github.token }}"),
        "the installer gets the job's own token, for the download through the API"
    );
    for step in [install, lint] {
        for key in ["if", "continue-on-error"] {
            assert!(
                step.get(key).is_none(),
                "a workflow lint step carries no `{key}`: a lint that did not run or failed fails the job; step: {step}"
            );
        }
    }
    assert!(
        ci.contains("require_success \"Format + governance\" \"${FMT_GOVERNANCE_RESULT}\""),
        "the CI gate requires the job that lints the workflow files on every run"
    );
}

#[test]
fn machine_authority_classifier_protects_required_gate_owners() {
    let classifier_path = repository_path("scripts/machine-authority-changed");
    let root = repository_root();

    for owner in [
        ".github/workflows/ci.yml",
        "scripts/tests/xtask_scripts_dogma_gates.sh",
    ] {
        let output = std::process::Command::new(&classifier_path)
            .current_dir(&root)
            .args(["--", owner])
            .output()
            .unwrap_or_else(|e| panic!("run {}: {e}", classifier_path.display()));
        assert!(
            output.status.success(),
            "machine-authority classifier must protect required gate owner `{owner}`: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

#[test]
fn machine_authority_classifier_protects_private_renderer_paths_without_existing_files() {
    let classifier_path = repository_path("scripts/machine-authority-changed");
    let fixture = tempfile::tempdir().expect("empty classifier fixture");

    // Classification depends on changed names, including deleted files. Each
    // positive is the only supplied path, so another owner cannot mask a miss.
    for (path, expected_code) in [
        ("crates/xtask/src/private_machine_codegen.rs", 0),
        ("crates/xtask/src/private_machine_render_tests.rs", 0),
        ("crates/xtask/src/private_machine_codegen_notes.rs", 1),
        ("crates/xtask/src/private_machine_render_tests_notes.rs", 1),
    ] {
        assert!(!fixture.path().join(path).exists());
        let output = std::process::Command::new(&classifier_path)
            .current_dir(fixture.path())
            .args(["--", path])
            .output()
            .unwrap_or_else(|e| panic!("run {}: {e}", classifier_path.display()));
        assert_eq!(
            output.status.code(),
            Some(expected_code),
            "machine-authority classification for absent `{path}`: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

#[test]
fn cargo_diagnostic_workflow_preserves_the_full_gate_set() {
    let cargo_yml = workflow_yml_path("cargo.yml");
    let cargo = std::fs::read_to_string(&cargo_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", cargo_yml.display()));
    let doc = read_workflow(&cargo_yml);

    assert_eq!(
        job_names(&doc, &cargo_yml),
        vec![
            "audit",
            "changes",
            "clippy",
            "dense-topology",
            "e2e-fast",
            "fmt-governance",
            "gate",
            "int-archives",
            "int-else",
            "int-mob",
            "int-rest",
            "locks",
            "machine-verify",
            "ratchets",
            "sdk-host",
            "sdk-web",
            "tlc-audits",
            "unit",
            "unit-archive",
            "wasm-check",
            "wasm-contract",
        ],
    );

    // The typed governance gates must bind every CI run — this is the
    // original intent of this test module and must survive lane reshuffles.
    for gate in [
        "make rmat-audit",
        "make seam-inventory",
        "make runtime-authority-bypass",
        "make storage-ambient-gate",
        "make wrapper-forwarding-gate",
        "make sync-meerkat-dogma-skill-docs",
        "make machine-authority-docs-gate",
        "make audit-generated-headers",
    ] {
        assert!(
            cargo.contains(gate),
            "cargo lane must run `{gate}` on every push"
        );
    }

    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("cargo workflow jobs mapping");
    let fmt_governance = jobs
        .get("fmt-governance")
        .and_then(serde_json::Value::as_object)
        .expect("fmt-governance job");
    assert!(
        fmt_governance.get("if").is_none(),
        "docs-only changes must not skip the always-run governance authority"
    );

    let machine_verify = jobs
        .get("machine-verify")
        .and_then(serde_json::Value::as_object)
        .expect("machine-verify job");
    let machine_condition = machine_verify
        .get("if")
        .and_then(serde_json::Value::as_str)
        .expect("machine-verify must have a path-gated condition");
    assert!(machine_condition.contains("machine_authority_changed"));
    let machine_steps = machine_verify
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .expect("machine-verify steps");
    assert!(machine_steps.iter().any(|step| {
        step.get("run")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|run| run.contains("make machine-verify"))
    }));
    assert!(
        cargo.lines().any(|line| {
            let line = line.trim();
            line.starts_with("uses: actions/setup-java@") && line.ends_with(" # v5")
        }),
        "cargo.yml installs Java with actions/setup-java, pinned to v5's commit"
    );
    assert!(cargo.contains("uses: ./.github/actions/setup-tlc-ci"));
    assert!(cargo.contains("scripts/machine-authority-changed"));
    assert!(cargo.contains("machine_authority_changed:"));

    let gate_needs = jobs
        .get("gate")
        .and_then(|gate| gate.get("needs"))
        .and_then(serde_json::Value::as_array)
        .expect("gate needs list");
    assert!(
        gate_needs
            .iter()
            .any(|need| need.as_str() == Some("machine-verify")),
        "the required aggregate gate must bind bounded TLC verification"
    );

    // The job runs the lane's machine-verify part only, under nightly.yml's
    // limit and per-run cap for the same step. The whole lane in one job
    // (`make machine-verify` without a part) takes several hours, ran under
    // no limit of its own and gave no shard a limit or a result of its own.
    assert!(
        machine_steps.iter().any(|step| {
            step.get("run")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|run| {
                    run.trim() == "make machine-verify MACHINE_VERIFY_PART=machine-verify"
                })
        }),
        "cargo.yml's machine-verify job runs the lane's machine-verify part, not the whole lane"
    );
    // The limit and the per-run cap are nightly.yml's: both jobs are read
    // here, so a change of one workflow without the other fails. 150 minutes
    // and 2400 s are sized for the slower kind of hosted runner (the
    // readings are in nightly.yml's job).
    let nightly = read_workflow(&workflow_yml_path("nightly.yml"));
    let nightly_machine_verify = nightly
        .pointer("/jobs/machine-verify")
        .and_then(serde_json::Value::as_object)
        .expect("nightly.yml's machine-verify job");
    for (workflow, job) in [
        ("cargo.yml", machine_verify),
        ("nightly.yml", nightly_machine_verify),
    ] {
        assert_eq!(
            job.get("timeout-minutes")
                .and_then(serde_json::Value::as_u64),
            Some(150),
            "{workflow}'s machine-verify job has the limit of the sweep's step, the same in cargo.yml and nightly.yml"
        );
        assert_eq!(
            job.get("env")
                .and_then(|env| env.get("TLC_RUN_CAP_SECS"))
                .and_then(serde_json::Value::as_str),
            Some("2400"),
            "{workflow}'s machine-verify job has the sweep's per-run TLC cap, the same in cargo.yml and nightly.yml"
        );
    }

    // The lane's audit shards run one per job, as ci.yml's tlc-audits job
    // runs them, from a matrix the changes job reads out of the lane script.
    let tlc_audits = jobs
        .get("tlc-audits")
        .and_then(serde_json::Value::as_object)
        .expect("cargo.yml runs the TLC audit shards in a tlc-audits job");
    assert_eq!(
        tlc_audits.get("if").and_then(serde_json::Value::as_str),
        Some("${{ needs.changes.outputs.machine_authority_changed == 'true' }}"),
        "the TLC audit shards run exactly on machine-authority changes"
    );
    assert_eq!(
        tlc_audits
            .get("strategy")
            .and_then(|strategy| strategy.get("matrix"))
            .and_then(|matrix| matrix.get("part"))
            .and_then(serde_json::Value::as_str),
        Some("${{ fromJSON(needs.changes.outputs.tlc_audit_shards) }}"),
        "the tlc-audits matrix is the shard list the changes job reads from the lane"
    );
    assert_eq!(
        tlc_audits
            .get("timeout-minutes")
            .and_then(serde_json::Value::as_u64),
        Some(60),
        "a TLC shard times out at 60 minutes, as in ci.yml"
    );
    assert_eq!(
        tlc_audits
            .get("env")
            .and_then(|env| env.get("TLC_RUN_CAP_SECS"))
            .and_then(serde_json::Value::as_str),
        Some("1800"),
        "cargo.yml's tlc-audits job has ci.yml's per-run TLC cap for the same shards"
    );
    let tlc_audits_text = job_step_text(tlc_audits);
    for required in [
        "crates/xtask/tests/machine_verify_all_tlc_test.sh --part",
        "uses: ./.github/actions/setup-tlc-ci",
    ] {
        assert!(
            tlc_audits_text.contains(required),
            "cargo.yml's tlc-audits job must contain `{required}`; job:\n{tlc_audits_text}"
        );
    }
    assert!(
        gate_needs
            .iter()
            .any(|need| need.as_str() == Some("tlc-audits"))
            && cargo.contains("${{ needs.tlc-audits.result }}"),
        "the required aggregate gate must bind the TLC audit shards"
    );

    // The workflow names no audit shard, so its matrix cannot become a list
    // kept by hand beside the lane's.
    let named_shard = cargo.lines().enumerate().find(|(_, line)| {
        line.match_indices("audits-").any(|(at, name)| {
            line[at + name.len()..]
                .chars()
                .next()
                .is_some_and(|next| next.is_ascii_lowercase())
        })
    });
    assert!(
        named_shard.is_none(),
        "cargo.yml must name no audit shard (the lane script lists them); found one at {named_shard:?}"
    );

    // The changes job's listing step, run here on this tree's lane, prints
    // exactly the shards ci.yml's matrix runs.
    let changes = jobs
        .get("changes")
        .and_then(serde_json::Value::as_object)
        .expect("changes job");
    assert_eq!(
        changes
            .get("outputs")
            .and_then(|outputs| outputs.get("tlc_audit_shards"))
            .and_then(serde_json::Value::as_str),
        Some("${{ steps.tlc-shards.outputs.shards }}"),
        "the changes job publishes the lane's shard list"
    );
    let listing = changes
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .find(|step| step.get("id").and_then(serde_json::Value::as_str) == Some("tlc-shards"))
        .and_then(|step| step.get("run"))
        .and_then(serde_json::Value::as_str)
        .expect("the changes job's tlc-shards step has a run script");
    let scratch = std::env::temp_dir().join(format!(
        "cargo-yml-tlc-shards-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos())
    ));
    std::fs::create_dir_all(&scratch).expect("create a scratch directory");
    let script = scratch.join("list-shards.sh");
    let output_file = scratch.join("github-output");
    std::fs::write(&script, listing).expect("write the listing step's script");
    std::fs::write(&output_file, "").expect("create the step's output file");
    let listed = std::process::Command::new("bash")
        .arg(&script)
        .current_dir(repository_root())
        .env("GITHUB_OUTPUT", &output_file)
        .output()
        .expect("run the listing step's script");
    let published = std::fs::read_to_string(&output_file).expect("read the step's output file");
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        listed.status.success(),
        "the tlc-shards step must succeed on this tree's lane: stdout={} stderr={}",
        String::from_utf8_lossy(&listed.stdout),
        String::from_utf8_lossy(&listed.stderr),
    );
    let published_shards: Vec<String> = published
        .lines()
        .find_map(|line| line.strip_prefix("shards="))
        .map(|json| serde_json::from_str(json).expect("the shards output is a JSON list"))
        .expect("the tlc-shards step writes a shards output");
    let ci_yml = workflow_yml_path("ci.yml");
    let ci_doc = read_workflow(&ci_yml);
    let ci_shards: Vec<String> = ci_doc
        .get("jobs")
        .and_then(|jobs| jobs.get("tlc-audits"))
        .and_then(|job| job.get("strategy"))
        .and_then(|strategy| strategy.get("matrix"))
        .and_then(|matrix| matrix.get("part"))
        .and_then(serde_json::Value::as_array)
        .expect("ci.yml's tlc-audits matrix parts")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        published_shards, ci_shards,
        "cargo.yml's derived matrix is the shard list ci.yml runs"
    );

    // Full-workspace verification (the changed-crates-only gate missed
    // dependent-crate breakage; do not reintroduce it as the only test gate).
    // Unit and integration execution jobs consume portable Nextest archives
    // built once per compatible Cargo profile. The archive contract self-test
    // pins the complete build scopes and fail-closed partitions; clippy covers
    // Core's members (the other products' packages excluded) with all
    // features (test-target lints run nightly).
    for lane in [
        "core_selection=\"$(node scripts/core-workspace-args.mjs)\"",
        "clippy \"${core_workspace[@]}\" --all-features",
        "uses: ./.github/actions/build-nextest-archive",
        "uses: ./.github/actions/run-nextest-archive",
        "family: unit",
        "family: int-heavy",
        "family: int-mob",
        "family: int-everything-else",
        "scripts/test-ci-nextest-archive.sh",
        "make e2e-fast",
        "make verify-schema-freshness",
        "make verify-sdk-codegen-freshness",
        "make machine-verify",
        "make audit",
    ] {
        assert!(cargo.contains(lane), "cargo lane must run `{lane}`");
    }

    assert!(
        !cargo.contains("buildbuddy"),
        "the cargo lane must not depend on BuildBuddy"
    );
    assert!(
        !cargo.contains("self-hosted"),
        "the cargo lane runs on free GitHub-hosted runners only"
    );
}

#[test]
fn nightly_covers_the_deferred_heavy_lanes() {
    let nightly_yml = workflow_yml_path("nightly.yml");
    let doc = read_workflow(&nightly_yml);

    // Schedule plus manual dispatch. Read as YAML 1.2, the bare `on:` key is
    // the string "on" (only YAML 1.1 readers make it the boolean true).
    let triggers = doc
        .get("on")
        .and_then(serde_json::Value::as_object)
        .unwrap_or_else(|| panic!("{} must have an `on:` mapping", nightly_yml.display()));
    assert!(
        triggers.contains_key("schedule"),
        "nightly must run on a cron"
    );
    assert!(triggers.contains_key("workflow_dispatch"));

    // What the jobs run, read from their steps and from the workflows they
    // call, never from the file's text: a text search passed for a lane named
    // only in a comment (the header names `make test-unit`) or inside a longer
    // command (`make lint` in `make lint-feature-matrix`, `make
    // machine-verify` in `make machine-verify-deep-compositions`).
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("nightly jobs mapping");
    let commands: Vec<String> = jobs
        .values()
        .filter_map(serde_json::Value::as_object)
        .flat_map(|job| {
            job_step_text(job)
                .lines()
                .map(|line| line.trim().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    // Together with the per-push cargo lane this must cover the complete
    // `make ci` target set — these are the targets deliberately moved off
    // the hot path, not dropped. Each is a whole step command. Three lanes
    // whose build took a hosted runner's memory, and the runner with it, run
    // through scripts/run-memory-limited: its label, then the lane's own
    // command, which the script runs unchanged inside a memory limit.
    for lane in [
        "bash scripts/run-memory-limited \"Clippy\" make lint",
        "make lint-feature-matrix",
        "make test-feature-matrix",
        "make test-minimal",
        "make test-surface-modularity",
        "make e2e-system",
        "make test-sdk-web",
        "bash scripts/run-memory-limited \"Release packaging\" make check-rust-release-packaging",
        // Moved off the PR hot path by the Cargo-only PR CI.
        "bash scripts/run-memory-limited \"Workspace unit tests\" make test-unit",
        // `make test-int` as rows: its one build of every test harness no
        // longer fits a hosted runner's disk, so the rows job runs the
        // same selection a few harnesses at a time, each row as this whole
        // step command (the matrix: scripts/ci-nightly-int-split.mjs).
        "bash scripts/ci-nightly-int-row.sh",
        "make e2e-fast",
        // The TLC lane's machine-verify part, exactly: the bounded adaptive
        // witness and the `machine-verify --all` sweep, which no per-change
        // lane runs. ci.yml's tlc-audits job runs the lane's audit shards on
        // every machine-authority change
        // (ci_runs_the_bounded_tlc_audits_on_machine_authority_changes).
        "make machine-verify MACHINE_VERIFY_PART=machine-verify",
        "make -j2 test-sdk-python test-sdk-typescript",
        // The shell tool's ignored real-shell rows, which no push or
        // pull-request lane runs. The script fetches the one pinned Nushell
        // release and makes a row that needs Nushell and finds no `nu` fail.
        "bash scripts/ci-nightly-nushell-rows.sh \"${RUNNER_TEMP}/pinned-nushell\"",
    ] {
        assert!(
            commands.iter().any(|command| command == lane),
            "a nightly job step must run `{lane}`"
        );
    }
    // The dense Mob topology and the whole Bazel graph, in full-fresh mode,
    // as jobs that call those workflows.
    let calls = |workflow: &str| {
        jobs.values()
            .filter(|job| job.get("uses").and_then(serde_json::Value::as_str) == Some(workflow))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        calls("./.github/workflows/mob-dense-topology.yml").len(),
        1,
        "nightly must call the dense Mob topology workflow"
    );
    let graph = calls("./.github/workflows/buildbuddy.yml");
    assert_eq!(graph.len(), 1, "nightly must call the BuildBuddy graph");
    assert_eq!(
        graph[0]
            .pointer("/with/mode")
            .and_then(serde_json::Value::as_str),
        Some("full-fresh"),
        "nightly runs the whole Bazel graph in full-fresh mode"
    );
}

#[test]
fn nightly_memory_limited_lanes_stop_sccache_first_and_cannot_fail_softly() {
    // Three nightly lanes run inside a memory limit
    // (scripts/run-memory-limited). The limit holds what runs inside the
    // script's control group: a compile that an sccache server left by an
    // earlier step runs is outside it and nothing says so, so each step
    // stops the server first, and a stop that fails (no server, no sccache)
    // must not fail the step. The lane is the step's last command, under the
    // runner's own shell, so its status is the step's, and neither the step
    // nor its job may continue on error or carry a condition of its own that
    // could skip the lane.
    //
    // A step is such a lane's when any command of its `run` names the
    // script, however it is spelled, so that a new step cannot run inside
    // the limit in another form. What follows the script's name on the
    // lane's own line (a `|| true`, a pipe, another make target) is held by
    // `nightly_covers_the_deferred_heavy_lanes`, which names each lane's
    // whole line.
    const STOP: &str = "sccache --stop-server >/dev/null 2>&1 || true";
    const LANE: &str = "bash scripts/run-memory-limited ";
    const SCRIPT: &str = "run-memory-limited";
    const STRICT: &str = "set -euo pipefail";
    let nightly_yml = workflow_yml_path("nightly.yml");
    let doc = read_workflow(&nightly_yml);
    assert!(
        doc.get("defaults").is_none(),
        "nightly sets no workflow default shell: a memory-limited step runs under the runner's"
    );
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("nightly jobs mapping");
    let mut limited = Vec::new();
    for (name, job) in jobs {
        let steps = job
            .get("steps")
            .and_then(serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for step in steps {
            let all_lines: Vec<&str> = step
                .get("run")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .collect();
            if !all_lines.iter().any(|line| line.contains(SCRIPT)) {
                continue;
            }
            limited.push(name.as_str());
            // The shell's strict mode may stand first: it cannot fail and
            // it weakens neither the stop nor the lane.
            let lines = all_lines
                .strip_prefix(&[STRICT])
                .unwrap_or(all_lines.as_slice());
            assert_eq!(
                lines.first().copied(),
                Some(STOP),
                "{name}: the step of a memory-limited lane first stops the sccache server, \
                 and cannot fail on that: {all_lines:?}"
            );
            let lane = lines.iter().position(|line| line.contains(SCRIPT));
            assert_eq!(
                lane,
                Some(lines.len() - 1),
                "{name}: the memory-limited lane is its step's last command, and the only \
                 one that names the script: {all_lines:?}"
            );
            let lane = lines.len() - 1;
            assert!(
                lines[lane].starts_with(LANE),
                "{name}: the lane runs the script as `{LANE}...`: {all_lines:?}"
            );
            // Only the packaging lane's own line may stand between the two.
            assert!(
                lines
                    .get(1..lane)
                    .unwrap_or_default()
                    .iter()
                    .all(|line| *line == "unset CARGO_TARGET_DIR"),
                "{name}: nothing but `unset CARGO_TARGET_DIR` stands between the stop and \
                 the lane: {all_lines:?}"
            );
            for (what, holder) in [("step", step), ("job", job)] {
                // Written out as `false` it says what its absence says; any
                // other value, an expression included, can continue.
                assert!(
                    matches!(
                        holder.get("continue-on-error"),
                        None | Some(serde_json::Value::Bool(false))
                    ),
                    "{name}: the {what} of a memory-limited lane must not continue on error"
                );
            }
            assert!(
                step.get("if").is_none(),
                "{name}: the step of a memory-limited lane has no condition of its own: a \
                 skipped lane leaves its job green"
            );
            assert!(
                step.get("shell").is_none() && job.get("defaults").is_none(),
                "{name}: a memory-limited step runs under the runner's own shell"
            );
        }
    }
    limited.sort_unstable();
    assert_eq!(
        limited,
        ["clippy-full", "release-packaging", "workspace-unit"],
        "the nightly jobs whose lane runs inside the memory limit"
    );

    // The docs mirror lag check reads main's tree, not the run's commit (a
    // run's own commit cannot hold the mirror that was made of it), and is
    // told the publication workflow's state, under which a lag is a notice
    // while that workflow is disabled.
    let lag = jobs
        .get("meta-docs-lag")
        .and_then(|job| job.get("steps"))
        .and_then(serde_json::Value::as_array)
        .expect("nightly's meta-docs-lag job has steps");
    let checkout = lag
        .iter()
        .find(|step| {
            step.get("uses")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|uses| uses.starts_with("actions/checkout@"))
        })
        .expect("the docs lag job checks the repository out");
    assert_eq!(
        checkout
            .pointer("/with/ref")
            .and_then(serde_json::Value::as_str),
        Some("main"),
        "the docs lag job reads main's tree"
    );
    assert_eq!(
        checkout
            .pointer("/with/fetch-depth")
            .and_then(serde_json::Value::as_u64),
        Some(0),
        "the docs lag job needs the whole history to place the mirrored commit"
    );
    let lag_commands: Vec<&str> = lag
        .iter()
        .filter_map(|step| step.get("run").and_then(serde_json::Value::as_str))
        .flat_map(str::lines)
        .map(str::trim)
        .collect();
    assert!(
        lag_commands.contains(&"--publication-state \"${state:-unknown}\""),
        "the docs lag check is told the publication workflow's state: {lag_commands:?}"
    );
}

#[test]
fn nightly_holds_a_bounded_number_of_hosted_slots() {
    // The account's 40 concurrent hosted jobs are shared with pull-request
    // and main CI. Nightly runs the BuildBuddy graph alone first, then a few
    // sequential chains: every other job needs exactly one job, no job is
    // needed by two others, and each runs under !cancelled() so a red job
    // never skips the rest of its chain.
    const ROOT: &str = "gcp-buildbuddy";
    const MAX_CHAINS: usize = 5;
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("nightly jobs mapping");
    let mut needed_by: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut chain_heads = 0;
    for (name, job) in jobs {
        let name = name.as_str();
        if name == ROOT {
            assert!(job.get("needs").is_none(), "{ROOT} runs first");
            // A graph-only dispatch (the pre-tag check) runs exactly this job.
            // Only the self-hosted graph's default-off repository gate skips
            // it on other runs (the chains below still run); a graph-only
            // dispatch always calls it, so a disabled graph fails there
            // instead of finishing green with nothing run.
            assert_eq!(
                job.get("if").and_then(serde_json::Value::as_str),
                Some("${{ vars.MEERKAT_GCP_BUILDBUDDY_ENABLED == 'true' || inputs.graph_only }}"),
                "{ROOT} runs on every nightly run while the self-hosted graph is enabled and on every graph-only dispatch"
            );
            continue;
        }
        let need = job
            .get("needs")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("nightly job {name} must need exactly one job (a chain)"));
        assert_eq!(
            job.get("if").and_then(serde_json::Value::as_str),
            Some("${{ !cancelled() && !inputs.graph_only }}"),
            "nightly job {name} must run under !cancelled() so a red predecessor does not skip it, and skip only on a graph-only dispatch"
        );
        *needed_by.entry(need.to_string()).or_default() += 1;
        if need == ROOT {
            chain_heads += 1;
        }
    }
    for (need, count) in &needed_by {
        if need != ROOT {
            assert_eq!(
                *count, 1,
                "{need} starts two nightly jobs: chains must not fan out"
            );
        }
        assert!(jobs.contains_key(need.as_str()), "unknown job {need}");
    }
    assert!(
        (1..=MAX_CHAINS).contains(&chain_heads),
        "nightly must run at most {MAX_CHAINS} chains after {ROOT} (found {chain_heads})"
    );
}

#[test]
fn nightly_exclusivity_runs_real_controls_with_its_own_budget() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = doc["jobs"]["machine-verify-exclusivity"]
        .as_object()
        .expect("dedicated transition-exclusivity job");
    assert_eq!(
        job["timeout-minutes"].as_str(),
        Some("${{ matrix.timeout_minutes }}")
    );
    let strategy = &job["strategy"];
    assert_eq!(strategy["fail-fast"].as_bool(), Some(false));
    assert_eq!(strategy["max-parallel"].as_u64(), Some(2));
    let groups = strategy["matrix"]["include"].as_array().expect("groups");
    let expected = [
        (
            "meerkat",
            110,
            1,
            // Include the existing playback reserve as well as close custody;
            // this sum matches the workflow's accumulated 1,494.85 seconds.
            19.85
                + 100.0
                + 400.0
                + 100.0
                + 175.0
                + 75.0
                + 100.0
                + 75.0
                + 75.0
                + 100.0
                + 100.0
                + 75.0
                + 100.0,
        ),
        (
            "mob",
            70,
            1,
            19.25 + 100.0 + 100.0 + 75.0 + 75.0 + 75.0 + 100.0 + 50.0 + 50.0 + 25.0,
        ),
        ("workgraph", 100, 1, 889.06 + 300.0 + 90.0),
        ("session_document", 80, 1, 709.41 + 145.0 + 10.0 + 15.0),
        // File upload adds the 26th machine. Reserve ten local seconds
        // for its exclusivity check (one second in the measured TLC run).
        // The scoped actor slot adds two runs outside the registry.
        // Reserve ten more local seconds (5.71 s together in nextest).
        ("remaining", 135, 26, 2012.59 + 10.0 + 15.0 + 10.0 + 10.0),
    ];
    assert_eq!(groups.len(), expected.len());
    for (row, (name, minutes, machines, local_seconds)) in groups.iter().zip(expected) {
        assert_eq!(row["group"].as_str(), Some(name));
        assert_eq!(row["timeout_minutes"].as_u64(), Some(minutes));
        assert_eq!(
            row["machines"].as_array().expect("machines").len(),
            machines
        );
        let slow_projection = local_seconds * 2.13 / 60.0 + 30.0;
        assert!(
            (minutes as f64) >= 1.3 * slow_projection,
            "{name} needs at least 1.3x slow projection"
        );
    }
    let gate = &doc["jobs"]["machine-verify-exclusivity-aggregate"];
    assert_eq!(gate["needs"].as_str(), Some("machine-verify-exclusivity"));
    assert_eq!(
        gate["steps"][0]["env"]["GROUPS_RESULT"].as_str(),
        Some("${{ needs.machine-verify-exclusivity.result }}")
    );
    assert_eq!(
        gate["steps"][0]["run"].as_str(),
        Some(r#"test "$GROUPS_RESULT" = success"#)
    );
    assert!(gate.get("continue-on-error").is_none());
    assert!(job.get("continue-on-error").is_none());
    assert!(
        gate["steps"][0].get("if").is_none(),
        "the aggregate gate step must always evaluate group results"
    );
    assert!(
        gate["steps"][0].get("continue-on-error").is_none(),
        "a failed aggregate gate step must fail its job"
    );
    let env = job["env"].as_object().expect("companion environment");
    for (name, value) in [
        ("TLC_RUN_CAP_SECS", "3300"),
        ("TLC_WORKERS", "4"),
        ("MEERKAT_EXCLUSIVITY_TLC", "1"),
        ("MACHINE_EXCLUSIVITY_GROUP", "${{ matrix.group }}"),
        (
            "JAVA_TOOL_OPTIONS",
            "-Xmx10g -Xmn512m -XX:ParallelGCThreads=4",
        ),
    ] {
        assert_eq!(env[name].as_str(), Some(value), "companion setting {name}");
    }
    assert!(
        job["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .any(|step| { step["run"].as_str() == Some("make machine-verify-exclusivity") }),
        "the nightly invokes the Make target that executes the real TLC controls"
    );
    let run_step = job["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .find(|step| step["run"].as_str() == Some("make machine-verify-exclusivity"))
        .expect("the real TLC step");
    assert!(
        run_step.get("if").is_none(),
        "the group TLC step must run for every matrix row"
    );
    assert!(
        run_step.get("continue-on-error").is_none(),
        "a failed group TLC step must fail its job"
    );
    assert_eq!(
        run_step["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}"),
        "runner context is only available to step env; retain the job's heap and GC options"
    );
    assert!(
        job["steps"].as_array().expect("steps").iter().any(|step| {
            step["uses"].as_str() == Some("./.github/actions/setup-cargo-tool-ci")
                && step["with"]["tool"].as_str() == Some("nextest")
        }),
        "the real controls use nextest to reject an empty test selection"
    );
    let failure_upload = job["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .find(|step| step["name"].as_str() == Some("Retain failed optimized companion inputs"))
        .expect("failure artifact upload");
    assert_eq!(failure_upload["if"].as_str(), Some("${{ failure() }}"));
    assert_eq!(
        failure_upload["with"]["path"].as_str(),
        Some(
            "${{ runner.temp }}/guard-prefix-failures-${{ github.run_id }}-${{ github.run_attempt }}-${{ matrix.group }}/"
        )
    );
    assert_eq!(failure_upload["with"]["retention-days"].as_u64(), Some(7));
    assert_eq!(
        failure_upload["with"]["if-no-files-found"].as_str(),
        Some("ignore")
    );
    assert!(failure_upload.get("continue-on-error").is_none());
    let delivery_controls = job["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .find(|step| step["name"].as_str() == Some("Detached delivery witness controls"))
        .expect("delivery witness mutation controls");
    assert_eq!(
        delivery_controls["if"].as_str(),
        Some("${{ matrix.group == 'remaining' }}")
    );
    assert_eq!(
        delivery_controls["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib detached_delivery_ --no-tests=fail --test-threads=1"
        )
    );
    assert!(delivery_controls.get("continue-on-error").is_none());
}

#[test]
fn guard_prefix_parser_is_in_the_regular_pr_tlc_selftest_lane() {
    let ci = read_workflow(&workflow_yml_path("ci.yml"));
    let lane = &ci["jobs"]["tlc-lane-selftest"];
    assert!(
        lane.get("if").is_none(),
        "the PR selftest lane must not be nightly-only"
    );
    assert!(
        lane["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .any(|step| step["run"].as_str() == Some("make tlc-lane-selftest"))
    );
    let makefile = std::fs::read_to_string(repository_path("Makefile")).expect("Makefile");
    let recipe = makefile
        .split("tlc-lane-selftest:\n")
        .nth(1)
        .expect("selftest target")
        .split("\n\n")
        .next()
        .expect("recipe");
    assert_eq!(
        recipe
            .matches("@python3 scripts/tests/test_exclusivity_guard_prefix.py")
            .count(),
        1
    );
    assert!(recipe.contains("@bash scripts/tests/xtask_scripts_dogma_gates.sh --lane-rows parts"));
}

#[test]
#[cfg(unix)]
fn exclusivity_make_executes_controls_once_and_preserves_failures() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let makefile = std::fs::read_to_string(repository_path("Makefile")).expect("Makefile");
    let recipe = makefile
        .split("machine-verify-exclusivity: xtask-build\n")
        .nth(1)
        .expect("companion recipe")
        .split("\n# Deep-profile TLC")
        .next()
        .expect("recipe end");
    let fixture = tempfile::tempdir().expect("fixture");
    let root = fixture.path();
    std::fs::create_dir(root.join("scripts")).expect("scripts");
    std::fs::create_dir(root.join("scripts/tests")).expect("script tests");
    std::fs::write(root.join("Makefile"), format!(
        "XTASK_BIN := ./xtask\n.PHONY: xtask-build\nxtask-build:;\nmachine-verify-exclusivity: xtask-build\n{recipe}"
    )).expect("recipe fixture");
    for (path, script) in [
        (
            "scripts/repo-cargo",
            r#"#!/bin/sh
printf 'cargo %s\n' "$*" >> "$CALLS"
if [ -n "${MEERKAT_GUARD_PREFIX_CONTROLS:-}" ]; then
    mkdir -p "$MEERKAT_GUARD_PREFIX_CONTROLS"
    printf 'exported fixture bytes\n' > "$MEERKAT_GUARD_PREFIX_CONTROLS/fixture.txt"
fi
if [ -n "${MEERKAT_GUARD_PERMUTATION_CONTROLS:-}" ]; then
    mkdir -p "$MEERKAT_GUARD_PERMUTATION_CONTROLS"
    printf 'exported fixture bytes\n' > "$MEERKAT_GUARD_PERMUTATION_CONTROLS/fixture.txt"
fi
if [ -n "${MEERKAT_DEAD_BINDING_CONTROLS:-}" ]; then
    mkdir -p "$MEERKAT_DEAD_BINDING_CONTROLS"
    printf 'exported fixture bytes\n' > "$MEERKAT_DEAD_BINDING_CONTROLS/fixture.txt"
fi
if [ -n "$FAIL_CONTROL" ]; then
    case "$*" in *"$FAIL_CONTROL"*) exit 42 ;; esac
fi
"#,
        ),
        (
            "xtask",
            r#"#!/bin/sh
printf 'xtask %s\n' "$*" >> "$CALLS"
if [ "$FAIL_TLC" = 1 ]; then exit 43; fi
"#,
        ),
    ] {
        let path = root.join(path);
        std::fs::write(&path, script).expect("fake command");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("executable");
    }
    std::fs::write(
        root.join("scripts/core-workspace-args.mjs"),
        "process.stdout.write('-p ' + process.argv.at(-1));\n",
    )
    .expect("argument fixture");
    for path in [
        "scripts/verify-exclusivity-guard-prefix.py",
        "scripts/tests/test_exclusivity_guard_prefix.py",
    ] {
        std::fs::write(
            root.join(path),
            r#"import os
import pathlib
import sys
line = "python " + pathlib.Path(__file__).name + " " + " ".join(sys.argv[1:])
with open(os.environ["CALLS"], "a") as stream:
    stream.write(line + "\n")
failure = os.environ.get("FAIL_CONTROL", "")
if failure and failure in line:
    sys.exit(44)
"#,
        )
        .expect("Python fixture");
    }
    let calls_path = root.join("calls");
    let roots = || {
        std::fs::read_dir(root)
            .expect("fixture roots")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| {
                path.file_name()
                    .expect("name")
                    .to_string_lossy()
                    .starts_with("meerkat-guard-prefix-controls.")
                    || path
                        .file_name()
                        .expect("name")
                        .to_string_lossy()
                        .starts_with("meerkat-guard-permutation-controls.")
                    || path
                        .file_name()
                        .expect("name")
                        .to_string_lossy()
                        .starts_with("meerkat-dead-binding-controls.")
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    let run = |group: &str, fail_control: &str, fail_tlc: bool| {
        let before = roots();
        std::fs::write(&calls_path, "").expect("reset calls");
        let output = Command::new("make")
            .current_dir(root)
            .args([
                "machine-verify-exclusivity",
                &format!("MACHINE_EXCLUSIVITY_GROUP={group}"),
            ])
            .env("TMPDIR", root)
            .env_remove("MEERKAT_GUARD_PREFIX_CONTROLS")
            .env_remove("MEERKAT_GUARD_PERMUTATION_CONTROLS")
            .env_remove("MEERKAT_DEAD_BINDING_CONTROLS")
            .env("CALLS", &calls_path)
            .env("FAIL_CONTROL", fail_control)
            .env("FAIL_TLC", if fail_tlc { "1" } else { "0" })
            .output()
            .expect("run recipe");
        assert_eq!(
            output.status.success(),
            fail_control.is_empty() && !fail_tlc,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let after = roots();
        let retained = after.difference(&before).collect::<Vec<_>>();
        let expected_status = match fail_control {
            "--lib guard_prefix_controls::"
            | "--lib guard_permutation_controls::"
            | "--lib guard_dead_binding_controls::" => Some(42),
            "--suite guard-prefix" | "--suite guard-permutation" | "--suite dead-binding" => {
                Some(44)
            }
            _ => None,
        };
        if let Some(status) = expected_status {
            assert_eq!(
                retained.len(),
                1,
                "failed exporter/verifier must retain its own root"
            );
            assert_eq!(
                std::fs::read_to_string(retained[0].join("exports/fixture.txt"))
                    .expect("retained fixture"),
                "exported fixture bytes\n"
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains(&format!("failed (status {status})")),
                "{stderr}"
            );
            assert!(
                stderr.contains(retained[0].to_str().expect("retained path")),
                "{stderr}"
            );
        } else {
            assert!(
                retained.is_empty(),
                "successful controls or pre-allocation failure must leave no new root"
            );
        }
        std::fs::read_to_string(&calls_path).expect("calls")
    };
    let workflow = read_workflow(&workflow_yml_path("nightly.yml"));
    let groups = workflow["jobs"]["machine-verify-exclusivity"]["strategy"]["matrix"]["include"]
        .as_array()
        .expect("groups");
    let mut semantic_calls = 0;
    let mut structural_enum_calls = 0;
    let mut guard_permutation_exports = 0;
    let mut guard_permutation_drivers = 0;
    let mut dead_binding_exports = 0;
    let mut dead_binding_drivers = 0;
    let mut guard_prefix_exports = 0;
    let mut guard_prefix_drivers = 0;
    let mut guard_prefix_parsers = 0;
    let mut operation_source_calls = 0;
    let mut session_llm_calls = 0;
    let mut oom_calls = 0;
    let mut claim_calls = 0;
    let mut kickoff_calls = 0;
    let mut removal_calls = 0;
    let mut submit_rejection_calls = 0;
    let mut rotation_calls = 0;
    let mut recovery_calls = 0;
    let mut image_calls = 0;
    let mut admission_calls = 0;
    let mut live_token_calls = 0;
    let mut run_start_calls = 0;
    let mut handoff_calls = 0;
    let mut deep_handoff_calls = 0;
    let mut deep_source_calls = 0;
    let mut deep_overlay_calls = 0;
    let mut finite_approval_calls = 0;
    let mut deep_finite_switch_calls = 0;
    let mut declared_calls = 0;
    for group in groups {
        let name = group["group"].as_str().expect("group name");
        let calls = run(name, "", false);
        assert!(calls.contains(&format!("--exclusivity-group {name}")));
        assert!(!calls.contains("--all"));
        assert_eq!(
            calls
                .lines()
                .filter(|line| line.starts_with("xtask "))
                .count(),
            1
        );
        let semantic = calls
            .matches("--test artifacts_semantic_model exclusivity_")
            .count();
        let structural_enums = calls
            .matches("--test structural_enum_domains structural_enum_domains_preserve_values_and_reject_marker_erasure")
            .count();
        assert_eq!(structural_enums, usize::from(name == "session_document"));
        structural_enum_calls += structural_enums;
        let guard_exports = calls.matches("--lib guard_prefix_controls::").count();
        let guard_drivers = calls
            .matches("python verify-exclusivity-guard-prefix.py --suite guard-prefix ")
            .count();
        let guard_parsers = calls
            .matches("python test_exclusivity_guard_prefix.py ")
            .count();
        let expected = usize::from(name == "workgraph");
        assert_eq!(
            (guard_exports, guard_drivers, guard_parsers),
            (expected, expected, expected)
        );
        guard_prefix_exports += guard_exports;
        guard_prefix_drivers += guard_drivers;
        guard_prefix_parsers += guard_parsers;
        let permutation_exports = calls.matches("--lib guard_permutation_controls::").count();
        let permutation_drivers = calls
            .matches("python verify-exclusivity-guard-prefix.py --suite guard-permutation ")
            .count();
        assert_eq!(
            (permutation_exports, permutation_drivers),
            (expected, expected)
        );
        guard_permutation_exports += permutation_exports;
        guard_permutation_drivers += permutation_drivers;
        let dead_exports = calls.matches("--lib guard_dead_binding_controls::").count();
        let dead_drivers = calls
            .matches("python verify-exclusivity-guard-prefix.py --suite dead-binding ")
            .count();
        assert_eq!((dead_exports, dead_drivers), (expected, expected));
        dead_binding_exports += dead_exports;
        dead_binding_drivers += dead_drivers;
        if name == "workgraph" {
            let chain = [
                "--lib workgraph_claim_witness_tlc_controls",
                "python test_exclusivity_guard_prefix.py ",
                "--lib guard_prefix_controls::",
                "python verify-exclusivity-guard-prefix.py --suite guard-prefix ",
                "--lib guard_permutation_controls::",
                "python verify-exclusivity-guard-prefix.py --suite guard-permutation ",
                "--lib guard_dead_binding_controls::",
                "python verify-exclusivity-guard-prefix.py --suite dead-binding ",
            ];
            let offsets = chain.map(|marker| calls.find(marker).expect("control in chain"));
            assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let operation_sources = calls
            .matches("--test operation_source_domains operation_source_domains_validate_complete_records_and_reject_field_erasure")
            .count();
        assert_eq!(operation_sources, usize::from(name == "session_document"));
        operation_source_calls += operation_sources;
        let session_llms = calls
            .matches("--test operation_source_domains session_llm_generated_helpers_and_malformed_shape_controls")
            .count();
        assert_eq!(session_llms, usize::from(name == "session_document"));
        session_llm_calls += session_llms;
        if name == "session_document" {
            let chain = [
                "--test artifacts_semantic_model exclusivity_",
                "--test structural_enum_domains structural_enum_domains_preserve_values_and_reject_marker_erasure",
                "--test operation_source_domains operation_source_domains_validate_complete_records_and_reject_field_erasure",
                "--test operation_source_domains session_llm_generated_helpers_and_malformed_shape_controls",
                "--lib exclusivity_tlc_oom_is_a_visible_failure",
            ];
            let offsets = chain.map(|marker| calls.find(marker).expect("control in chain"));
            assert!(offsets.windows(2).all(|pair| pair[0] < pair[1]));
        }
        let oom = calls
            .matches("--lib exclusivity_tlc_oom_is_a_visible_failure")
            .count();
        assert_eq!(
            (semantic, oom),
            if name == "session_document" {
                (1, 1)
            } else {
                (0, 0)
            }
        );
        let claims = calls
            .matches("--lib workgraph_claim_witness_tlc_controls")
            .count();
        assert_eq!(claims, usize::from(name == "workgraph"));
        claim_calls += claims;
        let kickoffs = calls
            .matches("--lib mob_kickoff_exclusivity_tlc_controls")
            .count();
        assert_eq!(kickoffs, usize::from(name == "mob"));
        kickoff_calls += kickoffs;
        let removals = calls
            .matches("--lib mob_member_removal_tlc_controls")
            .count();
        assert_eq!(removals, usize::from(name == "mob"));
        removal_calls += removals;
        let submissions = calls.matches("--lib submit_rejection_tlc_controls").count();
        assert_eq!(submissions, usize::from(name == "mob"));
        submit_rejection_calls += submissions;
        let rotations = calls
            .matches("--lib meerkat_rotation_witness_tlc_controls")
            .count();
        assert_eq!(rotations, usize::from(name == "meerkat"));
        rotation_calls += rotations;
        let recoveries = calls
            .matches("--lib recovery_cancellation_tlc_controls")
            .count();
        assert_eq!(recoveries, usize::from(name == "meerkat"));
        recovery_calls += recoveries;
        let images = calls.matches("--lib image_terminal_tlc_controls").count();
        assert_eq!(images, usize::from(name == "meerkat"));
        image_calls += images;
        let admissions = calls.matches("--lib image_admission_tlc_controls").count();
        assert_eq!(admissions, usize::from(name == "meerkat"));
        admission_calls += admissions;
        let live_tokens = calls.matches("--lib live_token_tlc_controls").count();
        assert_eq!(live_tokens, usize::from(name == "meerkat"));
        live_token_calls += live_tokens;
        let run_starts = calls
            .matches("--lib run_start_release_tlc_controls")
            .count();
        assert_eq!(run_starts, usize::from(name == "meerkat"));
        run_start_calls += run_starts;
        let handoffs = calls.matches("--lib routing_handoff_tlc_controls").count();
        assert_eq!(handoffs, usize::from(name == "meerkat"));
        handoff_calls += handoffs;
        let deep_handoffs = calls
            .matches("--lib deep_handoff_domain_tlc_controls")
            .count();
        assert_eq!(deep_handoffs, usize::from(name == "meerkat"));
        deep_handoff_calls += deep_handoffs;
        let deep_sources = calls
            .matches("--lib deep_operation_source_tlc_controls")
            .count();
        assert_eq!(deep_sources, usize::from(name == "meerkat"));
        deep_source_calls += deep_sources;
        let deep_overlays = calls
            .matches("--lib deep_peer_overlay_tlc_controls")
            .count();
        assert_eq!(deep_overlays, usize::from(name == "meerkat"));
        deep_overlay_calls += deep_overlays;
        let finite_approvals = calls
            .matches("--lib finite_switch_approval_tlc_controls")
            .count();
        assert_eq!(finite_approvals, usize::from(name == "meerkat"));
        finite_approval_calls += finite_approvals;
        let deep_finite_switches = calls
            .matches("--lib deep_finite_switch_domain_tlc_controls")
            .count();
        assert_eq!(deep_finite_switches, usize::from(name == "meerkat"));
        deep_finite_switch_calls += deep_finite_switches;
        let declared = calls
            .matches("--lib work_declared_release_tlc_controls")
            .count();
        assert_eq!(declared, usize::from(name == "remaining"));
        declared_calls += declared;
        assert_eq!(
            calls
                .matches("--lib actor_materialization_tlc_controls")
                .count(),
            usize::from(name == "remaining")
        );
        semantic_calls += semantic;
        oom_calls += oom;
        for line in calls.lines().filter(|line| line.contains("nextest run")) {
            assert!(line.contains("--no-tests=fail --test-threads=1"));
        }
    }
    assert_eq!(
        (
            semantic_calls,
            oom_calls,
            claim_calls,
            kickoff_calls,
            removal_calls,
            rotation_calls,
            recovery_calls,
            image_calls,
            admission_calls,
            run_start_calls,
            handoff_calls,
            declared_calls
        ),
        (1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1)
    );
    assert_eq!(live_token_calls, 1);
    assert_eq!(submit_rejection_calls, 1);
    assert_eq!(finite_approval_calls, 1);
    assert_eq!(deep_finite_switch_calls, 1);
    assert_eq!(structural_enum_calls, 1);
    assert_eq!(
        (
            guard_prefix_exports,
            guard_prefix_drivers,
            guard_prefix_parsers
        ),
        (1, 1, 1)
    );
    assert_eq!(
        (guard_permutation_exports, guard_permutation_drivers),
        (1, 1)
    );
    assert_eq!((dead_binding_exports, dead_binding_drivers), (1, 1));
    let all = run("", "", false);
    assert!(all.contains("--all"));
    assert_eq!(all.matches("nextest run").count(), 26);
    for marker in [
        "--lib actor_materialization_tlc_controls",
        "--lib deep_finite_switch_domain_tlc_controls",
        "--lib guard_prefix_controls::",
        "--lib guard_permutation_controls::",
        "python verify-exclusivity-guard-prefix.py --suite guard-prefix ",
        "python verify-exclusivity-guard-prefix.py --suite guard-permutation ",
        "--lib guard_dead_binding_controls::",
        "python verify-exclusivity-guard-prefix.py --suite dead-binding ",
    ] {
        assert_eq!(all.matches(marker).count(), 1, "no-group control {marker}");
    }
    assert_eq!(
        all.matches("python verify-exclusivity-guard-prefix.py ")
            .count(),
        3
    );
    assert_eq!(
        all.matches("python test_exclusivity_guard_prefix.py ")
            .count(),
        1
    );
    assert_eq!(operation_source_calls, 1);
    assert_eq!(session_llm_calls, 1);
    assert_eq!(
        all.matches("--test operation_source_domains session_llm_generated_helpers_and_malformed_shape_controls")
            .count(),
        1
    );
    assert_eq!(
        (deep_handoff_calls, deep_source_calls, deep_overlay_calls),
        (1, 1, 1)
    );
    run("meerkat", "meerkat_rotation_witness_tlc_controls", false);
    run("meerkat", "recovery_cancellation_tlc_controls", false);
    run("meerkat", "image_terminal_tlc_controls", false);
    run("meerkat", "image_admission_tlc_controls", false);
    run("meerkat", "finite_switch_approval_tlc_controls", false);
    run("meerkat", "deep_finite_switch_domain_tlc_controls", false);
    run("meerkat", "live_token_tlc_controls", false);
    run("meerkat", "run_start_release_tlc_controls", false);
    run("meerkat", "routing_handoff_tlc_controls", false);
    run("meerkat", "deep_handoff_domain_tlc_controls", false);
    run("meerkat", "deep_operation_source_tlc_controls", false);
    run("meerkat", "deep_peer_overlay_tlc_controls", false);
    assert!(!run("meerkat", "", true).contains("nextest run"));
    run("mob", "mob_kickoff_exclusivity_tlc_controls", false);
    run("mob", "mob_member_removal_tlc_controls", false);
    run("mob", "submit_rejection_tlc_controls", false);
    assert!(!run("mob", "", true).contains("nextest run"));
    let failed = run("workgraph", "workgraph_claim_witness_tlc_controls", false);
    assert!(!failed.contains("test_exclusivity_guard_prefix.py"));
    assert!(!failed.contains("--lib guard_prefix_controls::"));
    assert!(!failed.contains("verify-exclusivity-guard-prefix.py"));
    assert!(!failed.contains("--lib guard_permutation_controls::"));
    assert!(!failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "test_exclusivity_guard_prefix.py", false);
    assert!(!failed.contains("--lib guard_prefix_controls::"));
    assert!(!failed.contains("verify-exclusivity-guard-prefix.py"));
    assert!(!failed.contains("--lib guard_permutation_controls::"));
    assert!(!failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--lib guard_prefix_controls::", false);
    assert!(!failed.contains("verify-exclusivity-guard-prefix.py"));
    assert!(!failed.contains("--lib guard_permutation_controls::"));
    assert!(!failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--suite guard-prefix", false);
    assert!(!failed.contains("--lib guard_permutation_controls::"));
    assert!(!failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--lib guard_permutation_controls::", false);
    assert!(failed.contains("--suite guard-prefix"));
    assert!(!failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--suite guard-permutation", false);
    assert!(failed.contains("--lib guard_permutation_controls::"));
    assert!(failed.contains("--suite guard-prefix"));
    assert!(!failed.contains("--lib guard_dead_binding_controls::"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--lib guard_dead_binding_controls::", false);
    assert!(failed.contains("--suite guard-permutation"));
    assert!(!failed.contains("--suite dead-binding"));
    let failed = run("workgraph", "--suite dead-binding", false);
    assert!(failed.contains("--lib guard_dead_binding_controls::"));
    assert!(failed.contains("--suite guard-permutation"));
    assert!(!run("workgraph", "", true).contains("nextest run"));
    let failed = run("session_document", "artifacts_semantic_model", false);
    assert!(!failed.contains("operation_source_domains"));
    assert!(!failed.contains("structural_enum_domains"));
    assert!(!failed.contains("exclusivity_tlc_oom_is_a_visible_failure"));
    let failed = run("session_document", "structural_enum_domains", false);
    assert!(!failed.contains("operation_source_domains"));
    assert!(!failed.contains("exclusivity_tlc_oom_is_a_visible_failure"));
    assert!(!failed.contains("--lib guard_prefix_controls::"));
    let failed = run(
        "session_document",
        "operation_source_domains_validate_complete_records_and_reject_field_erasure",
        false,
    );
    assert!(!failed.contains("session_llm_generated_helpers_and_malformed_shape_controls"));
    assert!(!failed.contains("exclusivity_tlc_oom_is_a_visible_failure"));
    assert!(!failed.contains("--lib guard_prefix_controls::"));
    let failed = run(
        "session_document",
        "session_llm_generated_helpers_and_malformed_shape_controls",
        false,
    );
    assert_eq!(
        failed
            .matches("operation_source_domains_validate_complete_records_and_reject_field_erasure")
            .count(),
        1
    );
    assert!(!failed.contains("exclusivity_tlc_oom_is_a_visible_failure"));
    run(
        "session_document",
        "exclusivity_tlc_oom_is_a_visible_failure",
        false,
    );
    assert!(!run("session_document", "", true).contains("nextest run"));
    let failed = run("remaining", "work_declared_release_tlc_controls", false);
    assert!(!failed.contains("actor_materialization_tlc_controls"));
    run("remaining", "actor_materialization_tlc_controls", false);
    assert!(!run("remaining", "", true).contains("nextest run"));
}

#[test]
fn buildbuddy_workflow_is_called_only_by_nightly_and_release() {
    let ci_yml = workflow_yml_path("ci.yml");
    let cargo_yml = workflow_yml_path("cargo.yml");
    let nightly_yml = workflow_yml_path("nightly.yml");
    let release_yml = workflow_yml_path("release.yml");
    let buildbuddy_yml = workflow_yml_path("buildbuddy.yml");
    // The implementation stays workflow_call-only: nightly and the release
    // workflow are its callers, PR CI never is.
    // (Read as YAML 1.2, the bare `on` key is the string "on".)
    let doc = read_workflow(&buildbuddy_yml);
    let triggers = doc
        .get("on")
        .and_then(|t| t.as_object())
        .unwrap_or_else(|| panic!("{} must have an `on:` mapping", buildbuddy_yml.display()));
    let mut names: Vec<&str> = triggers.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec!["workflow_call"],
        "buildbuddy.yml must stay workflow_call-only behind its callers"
    );
    let calls_buildbuddy = |path: &Path| {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        text.lines()
            .any(|line| line.trim_start().starts_with("uses:") && line.contains("buildbuddy.yml"))
    };
    for caller in [&nightly_yml, &release_yml] {
        assert!(
            calls_buildbuddy(caller),
            "{} must call the BuildBuddy workflow in full-fresh mode",
            caller.display()
        );
    }
    for non_caller in [&ci_yml, &cargo_yml] {
        assert!(
            !calls_buildbuddy(non_caller),
            "{} must not call the BuildBuddy workflow",
            non_caller.display()
        );
    }
    let buildbuddy = std::fs::read_to_string(&buildbuddy_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", buildbuddy_yml.display()));
    assert!(
        buildbuddy.contains("MAX_SECONDS: \"3000\""),
        "the full-fresh graph is sized at 3000 seconds from control-plane start"
    );
    assert!(!buildbuddy.contains("queue: max"));
    let release = std::fs::read_to_string(&release_yml)
        .unwrap_or_else(|e| panic!("read {}: {e}", release_yml.display()));
    assert!(
        release.contains("release_validate_buildbuddy_full:"),
        "the tag path must gate on the full BuildBuddy graph"
    );
    assert!(
        release.contains(".schema_version == 4") && release.contains("github-hosted-cargo"),
        "require_ci_green must accept the Cargo PR CI attestation"
    );
    // The self-hosted graph is default off behind one repository variable:
    // every job in buildbuddy.yml that starts, syncs or scales GCP carries it,
    // and while it is off a tag validates on its exact-tree CI attestation,
    // with Cargo only for a legacy one
    // (scripts/test-gcp-buildbuddy-workflow-gate.sh plans every route).
    const GATE_ON: &str = "vars.MEERKAT_GCP_BUILDBUDDY_ENABLED == 'true'";
    const GATE_OFF: &str = "vars.MEERKAT_GCP_BUILDBUDDY_ENABLED != 'true'";
    let job_if = |workflow: &serde_json::Value, job: &str| -> String {
        workflow
            .get("jobs")
            .and_then(|jobs| jobs.get(job))
            .and_then(|job| job.get("if"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    for job in [
        "control-plane-up",
        "executors-up",
        "executors-down",
        "control-plane-down",
    ] {
        let condition = job_if(&doc, job);
        assert!(
            condition.contains(GATE_ON) && !condition.contains("||"),
            "buildbuddy.yml job {job} must run only while the self-hosted graph is enabled; if: {condition:?}"
        );
    }
    let release_doc = read_workflow(&release_yml);
    assert!(
        job_if(&release_doc, "release_validate_buildbuddy_full").contains(GATE_ON),
        "the tag runs the full BuildBuddy graph only while the self-hosted graph is enabled"
    );
    assert!(
        job_if(&release_doc, "release_validate_cargo").contains(GATE_OFF),
        "Cargo validates a legacy-attested tag only while the self-hosted graph is disabled"
    );
}

/// Bounded TLC runs on pull requests that touch machine authority: the
/// hand-written audits model check the generated machines against their
/// invariants and goals, which the drift ratchet alone does not. The lane
/// runs every audit shard of the canonical TLC lane on a machine-authority
/// change, inside the PR budget, with TLC from the shared setup-tlc-ci action
/// (its contents are pinned by scripts/tests/xtask_scripts_dogma_gates.sh),
/// and the CI gate requires it on such a change.
#[test]
fn ci_runs_the_bounded_tlc_audits_on_machine_authority_changes() {
    let ci_yml = workflow_yml_path("ci.yml");
    let doc = read_workflow(&ci_yml);
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("ci workflow jobs mapping");
    let job = jobs
        .get("tlc-audits")
        .and_then(serde_json::Value::as_object)
        .expect("tlc-audits job");
    assert_eq!(
        job.get("if").and_then(serde_json::Value::as_str),
        Some("${{ needs.changes.outputs.machine_authority == 'true' }}"),
        "the TLC audit lane runs exactly on machine-authority changes"
    );
    let parts: Vec<&str> = job
        .get("strategy")
        .and_then(|strategy| strategy.get("matrix"))
        .and_then(|matrix| matrix.get("part"))
        .and_then(serde_json::Value::as_array)
        .expect("tlc-audits matrix parts")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(
        parts,
        [
            "audits-a",
            "audits-b",
            "audits-c",
            "audits-d",
            "audits-e",
            "audits-f",
            "audits-g",
            "audits-h",
            "audits-i",
            "audits-j",
            "audits-k",
            "audits-l",
            "audits-m",
            "audits-n",
            "audits-o",
            "audits-q",
            "audits-r",
            "audits-s",
            "audits-t",
            "audits-u",
            "audits-v",
            "audits-w",
            "audits-x",
            "audits-y",
            "audits-z",
            "audits-aa",
            "audits-ab",
            "audits-ac",
            "audits-ad",
            "audits-ae",
            "audits-af",
            "audits-ag",
            "audits-ah",
            "audits-ai",
            "audits-aj",
            "audits-ak",
            "audits-al",
            "audits-am",
            "audits-an",
            "audits-ao",
            "audits-ap",
            "audits-aq",
            "audits-as",
            "audits-at",
            "audits-au",
            "audits-av",
            "audits-ax",
            "audits-ay",
            "audits-az",
            "audits-ba",
            "audits-bb",
            "audits-bc",
            "audits-bd"
        ],
        "every audit shard runs"
    );
    assert_eq!(
        job.get("timeout-minutes")
            .and_then(serde_json::Value::as_u64),
        Some(60),
        "a TLC shard times out at 60 minutes: a shard (audits-az) needs about 35 hosted"
    );
    assert_eq!(
        job.get("env")
            .and_then(|env| env.get("TLC_RUN_CAP_SECS"))
            .and_then(serde_json::Value::as_str),
        Some("1800"),
        "one TLC run of an audit shard is capped at 1800 s: the largest control of audits-az needs 12 to 15 minutes hosted"
    );
    let job_text = job_step_text(job);
    for required in [
        "crates/xtask/tests/machine_verify_all_tlc_test.sh",
        "--part \"${{ matrix.part }}\"",
        "uses: ./.github/actions/setup-tlc-ci",
    ] {
        assert!(
            job_text.contains(required),
            "tlc-audits must contain `{required}`; job:\n{job_text}"
        );
    }
    let ci = std::fs::read_to_string(&ci_yml).expect("read ci.yml");
    assert!(
        ci.contains("require_ran \"Bounded TLC audits\" \"${TLC_AUDITS_RESULT}\""),
        "the CI gate must require the TLC audits on a machine-authority change"
    );
}

/// The runtime authority bypass audit reads every production Rust source of
/// the workspace (among them the callers of the session service's mob-only
/// operator-instruction entry points, which any crate could add), so it runs
/// on every pull request that changes Rust or a governance path, in the
/// `ratchets` job, which every pull request runs and the CI gate requires.
#[test]
fn ci_runs_the_runtime_authority_bypass_audit_on_every_rust_change() {
    let ci_yml = workflow_yml_path("ci.yml");
    let doc = read_workflow(&ci_yml);
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("ci workflow jobs mapping");
    let ratchets = jobs
        .get("ratchets")
        .and_then(serde_json::Value::as_object)
        .expect("ratchets job");
    assert_eq!(
        ratchets.get("if").and_then(serde_json::Value::as_str),
        Some(
            "${{ !cancelled() && needs.changes.result == 'success' && needs.stagger.result == (github.event_name == 'pull_request' && 'skipped' || 'success') }}"
        ),
        "ratchets always run after successful classification and the expected stagger result"
    );
    let steps = ratchets
        .get("steps")
        .and_then(serde_json::Value::as_array)
        .expect("ratchets steps");
    let audit = steps
        .iter()
        .find(|step| {
            step.get("run").and_then(serde_json::Value::as_str)
                == Some("make runtime-authority-bypass")
        })
        .expect("the ratchets job runs the runtime authority bypass audit");
    assert_eq!(
        audit.get("if").and_then(serde_json::Value::as_str),
        Some(
            "${{ needs.changes.outputs.rust_changed == 'true' || needs.changes.outputs.governance_gates == 'true' }}"
        ),
        "the audit runs on every Rust change and on every governance change"
    );
    let ci = std::fs::read_to_string(&ci_yml).expect("read ci.yml");
    assert!(
        ci.contains("require_success \"Generation ratchets\""),
        "the CI gate requires the ratchets job"
    );
}

/// The wrapper forwarding gate reads every production impl of the traits
/// declared in `ci/trait-wrapper-forwarding.toml`, and any crate can add
/// one. It runs beside the runtime authority bypass audit, in the same job
/// and on the same condition.
#[test]
fn ci_runs_the_wrapper_forwarding_gate_on_every_rust_change() {
    let ci_yml = workflow_yml_path("ci.yml");
    let doc = read_workflow(&ci_yml);
    let steps = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .and_then(|jobs| jobs.get("ratchets"))
        .and_then(|ratchets| ratchets.get("steps"))
        .and_then(serde_json::Value::as_array)
        .expect("ratchets steps");
    let condition_of = |command: &str| {
        steps
            .iter()
            .find(|step| step.get("run").and_then(serde_json::Value::as_str) == Some(command))
            .unwrap_or_else(|| panic!("the ratchets job runs `{command}`"))
            .get("if")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let gate = condition_of("make wrapper-forwarding-gate");
    assert!(
        gate.is_some(),
        "the gate has a condition of its own: it is not left to a job-level default"
    );
    assert_eq!(
        gate,
        condition_of("make runtime-authority-bypass"),
        "the gate runs whenever the runtime authority bypass audit runs"
    );
}

/// The typed governance gates run in CI on the agent gate's governance paths
/// (machine authority or a dogma document), where the pre-push hook's
/// changed-path ratchets ran them, in a job of their own, and the CI gate
/// requires them on such a change.
#[test]
fn ci_runs_the_typed_governance_gates_on_governance_changes() {
    let ci_yml = workflow_yml_path("ci.yml");
    let doc = read_workflow(&ci_yml);
    let jobs = doc
        .get("jobs")
        .and_then(serde_json::Value::as_object)
        .expect("ci workflow jobs mapping");
    let job = jobs
        .get("governance-gates")
        .and_then(serde_json::Value::as_object)
        .expect("governance-gates job");
    assert_eq!(
        job.get("if").and_then(serde_json::Value::as_str),
        Some("${{ needs.changes.outputs.governance_gates == 'true' }}"),
        "the governance gates run exactly on governance changes"
    );
    let job_text = job_step_text(job);
    assert!(
        job_text.contains("make rmat-audit seam-inventory"),
        "governance-gates must run the audit gates; job:\n{job_text}"
    );
    // The machine-authority docs gate runs in a job of its own, on the same
    // condition, so the two halves run in parallel.
    let docs = jobs
        .get("governance-docs-gate")
        .and_then(serde_json::Value::as_object)
        .expect("governance-docs-gate job");
    assert_eq!(
        docs.get("if").and_then(serde_json::Value::as_str),
        Some("${{ needs.changes.outputs.governance_gates == 'true' }}"),
        "the docs gate runs exactly on governance changes"
    );
    let docs_text = job_step_text(docs);
    assert!(
        docs_text.contains("make machine-authority-docs-gate"),
        "governance-docs-gate must run the machine-authority docs gate; job:\n{docs_text}"
    );
    let ci = std::fs::read_to_string(&ci_yml).expect("read ci.yml");
    for contract in [
        "governance_gates: ${{ steps.plan.outputs.governance_gates }}",
        "GOVERNANCE_GATES: ${{ needs.changes.outputs.governance_gates }}",
        "require_ran \"Typed governance gates\" \"${GOVERNANCE_GATES_RESULT}\"",
        "require_ran \"Typed governance gates (machine-authority docs)\" \"${GOVERNANCE_DOCS_GATE_RESULT}\"",
    ] {
        assert!(ci.contains(contract), "CI must carry `{contract}`");
    }
}

#[test]
fn nightly_live_context_deferral_controls_run_only_in_meerkat_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Live context deferral witness controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(
        control["if"].as_str(),
        Some("${{ matrix.group == 'meerkat' }}")
    );
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib live_context_deferral_ --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}

#[test]
fn nightly_remote_turn_custody_controls_run_only_in_mob_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Remote-turn custody witness controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(control["if"].as_str(), Some("${{ matrix.group == 'mob' }}"));
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib mob_remote_turn_custody_ --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}

#[test]
fn nightly_placed_completion_custody_controls_run_only_in_mob_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Placed-completion custody witness controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(control["if"].as_str(), Some("${{ matrix.group == 'mob' }}"));
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib mob_placed_completion_custody_ --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}

#[test]
fn nightly_placed_kickoff_custody_controls_run_only_in_mob_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Placed-kickoff custody witness controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(control["if"].as_str(), Some("${{ matrix.group == 'mob' }}"));
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib mob_placed_kickoff_custody_ --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}

#[test]
fn nightly_mob_binding_helper_controls_run_only_in_mob_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Mob binding helper conformance controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(control["if"].as_str(), Some("${{ matrix.group == 'mob' }}"));
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib mob_binding_helpers_tlc_controls --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}

#[test]
fn nightly_host_generation_recovery_controls_run_only_in_mob_group() {
    let doc = read_workflow(&workflow_yml_path("nightly.yml"));
    let job = &doc["jobs"]["machine-verify-exclusivity"];
    let steps = job["steps"].as_array().expect("steps");
    let controls: Vec<_> = steps
        .iter()
        .filter(|step| step["name"].as_str() == Some("Host-generation recovery controls"))
        .collect();
    assert_eq!(controls.len(), 1);
    let control = controls[0];
    assert_eq!(control["if"].as_str(), Some("${{ matrix.group == 'mob' }}"));
    assert!(control.get("continue-on-error").is_none());
    assert_eq!(
        control["run"].as_str(),
        Some(
            "./scripts/repo-cargo nextest run -p xtask --features machine-authority --lib mob_generation_recovery_ --no-tests=fail --test-threads=1"
        )
    );
    assert_eq!(
        control["env"]["JAVA_TOOL_OPTIONS"].as_str(),
        Some("${{ env.JAVA_TOOL_OPTIONS }} -Djava.io.tmpdir=${{ runner.temp }}")
    );
}
