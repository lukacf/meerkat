#![allow(clippy::expect_used, clippy::panic)]

#[cfg(feature = "machine-authority")]
use std::collections::BTreeSet;
#[cfg(feature = "machine-authority")]
use std::fmt::Write as _;
use std::fs;

use super::*;
#[cfg(feature = "machine-authority")]
use meerkat_machine_codegen::render_composition_ci_cfg;
#[cfg(feature = "machine-authority")]
use meerkat_machine_schema::{
    EnumSchema, InitSchema, MachineSchema, RustBinding, SemanticCoverageEntry, StateSchema,
    TransitionSchema, VariantSchema,
};
use tempfile::tempdir;

#[test]
fn snake_case_handles_kernel_machine_names_and_composition_names() {
    assert_eq!(machine_slug("MeerkatMachine"), "meerkat_machine");
    assert_eq!(machine_slug("MobMachine"), "mob_machine");
    assert_eq!(composition_slug("meerkat_mob_seam"), "meerkat_mob_seam");
    assert_eq!(to_snake_case("Mob Machine"), "mob_machine");
}

#[test]
fn output_paths_land_under_canonical_specs_dirs() {
    let root = repo_root().expect("repo root");
    assert_eq!(
        machine_model_path(&root, "meerkat_machine"),
        root.join("specs/machines/meerkat_machine/model.tla")
    );
    assert_eq!(
        composition_model_path(&root, "meerkat_mob_seam"),
        root.join("specs/compositions/meerkat_mob_seam/model.tla")
    );
}

#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn tlc_success_uses_process_status_not_stdout_folklore() {
    use std::os::unix::process::ExitStatusExt;

    let failed = std::process::ExitStatus::from_raw(1 << 8);
    assert!(
        !tlc_run_succeeded(&failed),
        "failed TLC process status must not be overridden by parsed stdout"
    );

    let succeeded = std::process::ExitStatus::from_raw(0);
    assert!(tlc_run_succeeded(&succeeded));
}

#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn exclusivity_tlc_oom_is_a_visible_failure() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    // Isolate JVM settings in a child test process, without mutating the
    // environment shared by other tests or the nightly's real model runs.
    if std::env::var("MEERKAT_TLC_OOM_CONTROL_CHILD").as_deref() != Ok("1") {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "machines::tests::exclusivity_tlc_oom_is_a_visible_failure",
                "--nocapture",
            ])
            .env("MEERKAT_TLC_OOM_CONTROL_CHILD", "1")
            .env("JAVA_TOOL_OPTIONS", "-Xmx64m -Xmn16m")
            .env_remove("JDK_JAVA_OPTIONS")
            .output()
            .expect("run isolated tiny-heap control");
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    }
    let dir = tempdir().expect("OOM fixture directory");
    fs::write(
        dir.path().join("exclusivity.tla"),
        "---- MODULE exclusivity ----\nEXTENDS Naturals\nVARIABLE payload\n\
         Init == payload = [i \\in 1..100000000 |-> i]\n\
         Next == UNCHANGED payload\n\
         Spec == Init /\\ [][Next]_payload\n\
         NoAmbiguousTransition == TRUE\n====\n",
    )
    .expect("write allocation fixture");
    fs::write(
        dir.path().join("exclusivity-ci.cfg"),
        "SPECIFICATION Spec\nINVARIANT NoAmbiguousTransition\nCHECK_DEADLOCK FALSE\n",
    )
    .expect("write allocation config");
    let captured = run_tlc_capture(
        dir.path(),
        "exclusivity_oom_control",
        "exclusivity-ci.cfg",
        VerifyProfile::Ci,
        TlcRunBudget {
            workers: 1,
            cap: Duration::from_mins(1),
            gc_threads: Some(1),
            heap_mb: Some(64),
        },
        true,
    );
    let error = captured.result.expect_err("an exhausted JVM cannot pass");
    assert!(matches!(
        error.downcast_ref::<TlcRunError>(),
        Some(TlcRunError::Failed { .. })
    ));
    assert!(
        captured.output.contains("Java heap space"),
        "{}",
        captured.output
    );
    assert!(captured.output.contains("verification FAILED"));
    assert!(captured.output.contains("larger runner"));
    assert!(!error.to_string().contains("INCOMPLETE"));
}

#[test]
fn owner_tests_are_registered_only_for_remaining_canonical_surfaces() {
    let meerkat = owner_test_specs_for_machine("meerkat_machine");
    assert_eq!(meerkat.len(), 5);
    assert!(
        meerkat
            .iter()
            .all(|spec| spec.package == "meerkat-integration-tests")
    );
    // A deferred request owes two facts, each a required entry of its own:
    // the phase is unchanged, and the active visibility state is untouched.
    for required in [
        "session_tool_visibility_kernel_accepts_deferred_request_without_phase_change",
        "session_tool_visibility_kernel_deferred_request_leaves_active_state_untouched",
    ] {
        assert!(
            meerkat.iter().any(|spec| spec.filter == required),
            "{required} is a required owner test of the session machine"
        );
    }

    let mob = owner_test_specs_for_machine("mob_machine");
    assert_eq!(mob.len(), 1);
    assert!(mob.iter().all(|spec| spec.package == "meerkat-mob"));
}

/// The test features of the package whose manifest is at `manifest` (a path
/// from the repository root), as scripts/ci-products.mjs testFeaturesOf
/// defines them: the features its
/// `[package.metadata.meerkat.standalone-tests]` lists, then
/// `workspace-tests` when the package declares that feature.
fn manifest_test_features(package: &str, manifest: &str) -> Vec<String> {
    let path = repo_root().expect("repo root").join(manifest);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    let manifest: toml::Value =
        toml::from_str(&text).unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
    assert_eq!(
        manifest
            .get("package")
            .and_then(|table| table.get("name"))
            .and_then(toml::Value::as_str),
        Some(package),
        "{} is not the manifest of {package}",
        path.display()
    );
    let mut features: Vec<String> = manifest
        .get("package")
        .and_then(|table| table.get("metadata"))
        .and_then(|metadata| metadata.get("meerkat"))
        .and_then(|meerkat| meerkat.get("standalone-tests"))
        .and_then(|tests| tests.get("features"))
        .and_then(toml::Value::as_array)
        .map(|listed| {
            listed
                .iter()
                .map(|feature| {
                    feature
                        .as_str()
                        .unwrap_or_else(|| panic!("{}: a feature is no string", path.display()))
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    if manifest
        .get("features")
        .and_then(|declared| declared.get("workspace-tests"))
        .is_some()
    {
        features.push("workspace-tests".to_string());
    }
    features
}

/// The Cargo-backed steps of `machine-verify` name a package's test features
/// by hand. A library test of such a package stops on its test-feature canary
/// unless the command passes every one of them, so a feature added to a
/// package's list has to reach the step that builds that package's tests.
/// This row holds the hand-written lists to the manifests.
#[test]
fn cargo_backed_steps_pass_each_packages_test_features() {
    const MANIFESTS: &[(&str, &str)] = &[
        ("meerkat-integration-tests", "tests/integration/Cargo.toml"),
        ("meerkat-mob", "crates/meerkat-mob/Cargo.toml"),
    ];
    for slug in ["meerkat_machine", "mob_machine"] {
        for spec in owner_test_specs_for_machine(slug) {
            let manifest = MANIFESTS
                .iter()
                .find_map(|(package, manifest)| (*package == spec.package).then_some(*manifest))
                .unwrap_or_else(|| panic!("no manifest is listed here for {}", spec.package));
            assert_eq!(
                spec.features,
                manifest_test_features(spec.package, manifest),
                "the owner test {}::{}/{} must pass the test features of {}",
                spec.package,
                spec.target,
                spec.filter,
                spec.package
            );
        }
    }
    // The generated kernel tests are a step of machines.rs alone.
    #[cfg(feature = "machine-authority")]
    assert_eq!(
        KERNEL_TEST_FEATURES,
        manifest_test_features(
            "meerkat-machine-kernels",
            "crates/meerkat-machine-kernels/Cargo.toml"
        ),
        "the generated kernel tests must pass the test features of meerkat-machine-kernels"
    );
}

/// A repository root whose `scripts/repo-cargo` is a stand-in that prints
/// what a test binary would print, so the owner-test step runs without a
/// build.
#[cfg(all(unix, feature = "machine-authority"))]
fn root_with_stand_in_cargo(script: &str) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().expect("tempdir");
    let scripts = dir.path().join("scripts");
    fs::create_dir_all(&scripts).expect("create scripts dir");
    let cargo = scripts.join("repo-cargo");
    fs::write(&cargo, script).expect("write the stand-in repo-cargo");
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o755))
        .expect("mark the stand-in repo-cargo executable");
    dir
}

#[cfg(all(unix, feature = "machine-authority"))]
fn canonical_machine_entry(slug: &str) -> MachineEntry {
    CanonicalRegistry::load()
        .select(&SelectionArgs {
            all: false,
            machines: vec![slug.to_string()],
            compositions: Vec::new(),
        })
        .expect("select one canonical machine")
        .machines
        .into_iter()
        .next()
        .expect("one machine entry")
}

/// What `cargo test <name> -- --exact` prints when no test has that name: the
/// lines main printed for the session machine's fourth owner test. The
/// process succeeds.
#[cfg(all(unix, feature = "machine-authority"))]
const STAND_IN_CARGO_SELECTS_NOTHING: &str = r#"#!/bin/sh
echo
echo "running 0 tests"
echo
echo "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 13 filtered out; finished in 0.00s"
"#;

/// A test binary in which the named test exists, runs and passes. The name
/// is the first argument after `test -p <package>` and an optional
/// `--features <list>`.
#[cfg(all(unix, feature = "machine-authority"))]
const STAND_IN_CARGO_RUNS_THE_NAMED_TEST: &str = r#"#!/bin/sh
shift 3
if [ "$1" = "--features" ]; then shift 2; fi
echo
echo "running 1 test"
echo "test $1 ... ok"
echo
echo "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s"
"#;

/// A test binary in which the named test runs and fails.
#[cfg(all(unix, feature = "machine-authority"))]
const STAND_IN_CARGO_FAILS_THE_NAMED_TEST: &str = r#"#!/bin/sh
shift 3
if [ "$1" = "--features" ]; then shift 2; fi
echo
echo "running 1 test"
echo "test $1 ... FAILED"
echo
echo "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s"
exit 101
"#;

/// A listed owner test is required. One that selects no test must fail the
/// step, in a line of its own that names the machine and the test.
#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn an_owner_test_that_selects_no_test_fails_the_step_naming_the_machine_and_the_test() {
    let root = root_with_stand_in_cargo(STAND_IN_CARGO_SELECTS_NOTHING);
    let machine = canonical_machine_entry("meerkat_machine");
    let first = &owner_test_specs_for_machine("meerkat_machine")[0];

    let error = run_machine_owner_tests(root.path(), &machine)
        .expect_err("a required owner test that selected no test must fail the step");

    let line = format!("{error:#}");
    assert!(
        line.contains("selected no test"),
        "the failure must say that nothing was selected: {line}"
    );
    assert!(
        line.contains(machine.schema.machine.as_str()),
        "the failure must name the machine: {line}"
    );
    assert!(
        line.contains(&format!(
            "{}::{}/{}",
            first.package, first.target, first.filter
        )),
        "the failure must name the owner test: {line}"
    );
}

/// The control: owner tests that exist, run and pass still pass the step, for
/// both machines that have any (with and without test features).
#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn owner_tests_that_run_and_pass_pass_the_step() {
    let root = root_with_stand_in_cargo(STAND_IN_CARGO_RUNS_THE_NAMED_TEST);
    for slug in ["meerkat_machine", "mob_machine"] {
        let machine = canonical_machine_entry(slug);
        run_machine_owner_tests(root.path(), &machine).unwrap_or_else(|error| {
            panic!("owner tests of {slug} ran and passed, so the step must pass: {error:#}")
        });
    }
}

/// A failing owner test is still reported as a failure, not as an empty
/// selection.
#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn an_owner_test_that_fails_fails_the_step_as_a_failure() {
    let root = root_with_stand_in_cargo(STAND_IN_CARGO_FAILS_THE_NAMED_TEST);
    let machine = canonical_machine_entry("mob_machine");

    let error = run_machine_owner_tests(root.path(), &machine)
        .expect_err("a failing owner test must fail the step");

    let line = format!("{error:#}");
    assert!(
        line.contains("owner test failed for"),
        "a failing test is a failure: {line}"
    );
    assert!(
        !line.contains("selected no test"),
        "a failing test selected a test: {line}"
    );
}

/// A test binary that colours its result line, as the test harness does
/// under `--color always`, unless its own arguments ask for `--color never`.
/// The coloured line is the harness's own: `ok` between escape codes.
#[cfg(all(unix, feature = "machine-authority"))]
const STAND_IN_CARGO_COLOURS_UNLESS_ASKED_FOR_PLAIN: &str = r#"#!/bin/sh
plain=no
previous=
for argument in "$@"; do
  if [ "$previous" = "--color" ] && [ "$argument" = "never" ]; then plain=yes; fi
  previous=$argument
done
echo
echo "running 1 test"
if [ "$plain" = "yes" ]; then
  echo "test the_owner_test ... ok"
  echo
  echo "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s"
else
  printf 'test the_owner_test ... \033[32mok\033[m\017\n\n'
  printf 'test result: \033[32mok\033[m\017. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s\n'
fi
"#;

/// The step counts the harness's plain result line, so it asks the harness
/// for plain output itself and does not rely on what its pipe makes the
/// harness choose.
#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn the_owner_test_step_asks_the_test_harness_for_plain_output() {
    let root = root_with_stand_in_cargo(STAND_IN_CARGO_COLOURS_UNLESS_ASKED_FOR_PLAIN);
    for slug in ["meerkat_machine", "mob_machine"] {
        let machine = canonical_machine_entry(slug);
        run_machine_owner_tests(root.path(), &machine).unwrap_or_else(|error| {
            panic!(
                "the step must ask for `--color never`, or a coloured result line reads as no \
                 passed test for {slug}: {error:#}"
            )
        });
    }
}

/// A read error ends the relay: the whole lines read before it are kept, and
/// the error is returned, for the step to report once it has waited for the
/// child.
#[cfg(feature = "machine-authority")]
#[test]
fn owner_test_output_relay_keeps_what_was_read_and_returns_the_read_error() {
    use std::io::Read as _;

    struct BrokenPipe;
    impl std::io::Read for BrokenPipe {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the pipe broke",
            ))
        }
    }

    let lines = "running 1 test\ntest result: ok. 1 passed; 0 failed\n";

    let mut kept = String::new();
    let error = relay_owner_test_output(
        std::io::BufReader::new(std::io::Cursor::new(lines).chain(BrokenPipe)),
        &mut kept,
    )
    .expect_err("the read error must be returned");
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(kept, lines);

    let mut kept = String::new();
    relay_owner_test_output(std::io::Cursor::new(lines), &mut kept)
        .expect("a reader that ends is no error");
    assert_eq!(kept, lines);
}

/// The decision itself, on the lines a test binary prints: a succeeded
/// process counts as a pass only when the binary reports a passed test.
#[cfg(feature = "machine-authority")]
#[test]
fn owner_test_outcome_needs_a_passed_test_under_a_succeeded_process() {
    let ran = "\nrunning 1 test\ntest runtime::tests::the_owner_test ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s\n";
    assert_eq!(owner_test_outcome(true, ran), OwnerTestOutcome::Passed);
    // A test that writes to the process's stdout lands inside its own
    // `test <name> ... ok` line; the result line still starts its own.
    let wrote = "running 1 test\ntest runtime::tests::the_owner_test ... a line the test wrote\nok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out; finished in 0.00s\n";
    assert_eq!(owner_test_outcome(true, wrote), OwnerTestOutcome::Passed);

    // What main printed: no test has the name.
    let nothing = "\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 13 filtered out; finished in 0.00s\n";
    assert_eq!(
        owner_test_outcome(true, nothing),
        OwnerTestOutcome::SelectedNothing
    );
    // An ignored test did not run.
    let ignored = "running 1 test\ntest runtime::tests::the_owner_test ... ignored\n\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 12 filtered out; finished in 0.00s\n";
    assert_eq!(
        owner_test_outcome(true, ignored),
        OwnerTestOutcome::SelectedNothing
    );
    // A run that says nothing readable about its tests proves no pass.
    for silent in [
        "",
        "test runtime::tests::the_owner_test ... ok\n",
        "test result: ok. some passed; 0 failed\n",
        "  test result: ok. 1 passed; 0 failed\n",
        "test result: FAILED. 1 passed; 1 failed\n",
        // The harness's result line under `--color always`, as it printed
        // it: the codes sit inside the words the step reads. Not counted;
        // the step asks for plain output so that this line never comes.
        "test result: \u{1b}[32mok\u{1b}[m\u{f}. 1 passed; 0 failed; 0 ignored; 0 measured; 127 filtered out\n",
    ] {
        assert_eq!(
            owner_test_outcome(true, silent),
            OwnerTestOutcome::SelectedNothing,
            "no passed test is reported in {silent:?}"
        );
    }

    // The printed lines only add a requirement: a failed process is a
    // failure whatever it printed.
    assert_eq!(owner_test_outcome(false, ran), OwnerTestOutcome::Failed);
    assert_eq!(owner_test_outcome(false, nothing), OwnerTestOutcome::Failed);
}

#[cfg(feature = "machine-authority")]
#[test]
fn semantic_coverage_rejects_all_anchor_all_scenario_entries() {
    let anchors = BTreeSet::from(["runtime", "schema"]);
    let scenarios = BTreeSet::from(["happy", "failure"]);
    let err = meerkat_machine_schema::validate_semantic_entries(
        "machine TestMachine",
        "transition",
        &BTreeSet::from(["Apply"]),
        &[SemanticCoverageEntry {
            name: "Apply".to_string(),
            anchor_ids: vec!["runtime".to_string(), "schema".to_string()],
            scenario_ids: vec!["happy".to_string(), "failure".to_string()],
        }],
        &anchors,
        &scenarios,
        meerkat_machine_schema::CoverageValidationMode::RequireEntries,
    )
    .expect_err("all-anchor/all-scenario coverage should be rejected");

    assert!(
        err.to_string().contains("not tautological"),
        "unexpected error: {err:#}"
    );
}

/// The workflow and its anti-drift checks are the same for every selection,
/// so this unit test runs them over a small canonical machine and a
/// composition that contains it. The largest pair (`meerkat_machine` with
/// `meerkat_mob_seam`) takes minutes in an unoptimized build; the
/// xtask integration suite's
/// `drift_check_reports_missing_and_stale_generated_files_for_canonical_selection`
/// covers it.
#[test]
fn machine_workflow_red_ok_detects_missing_and_stale_generated_artifacts() {
    let registry = CanonicalRegistry::load();
    let selection = registry
        .select(&SelectionArgs {
            all: false,
            machines: vec!["runtime_delivery".to_string()],
            compositions: vec!["job_runtime_delivery".to_string()],
        })
        .expect("selection should resolve representative canonical workflow artifacts");
    let dir = tempdir().expect("tempdir");
    let selected_machine_dir = dir
        .path()
        .join("specs/machines/runtime_delivery")
        .display()
        .to_string();
    let selected_composition_dir = dir
        .path()
        .join("specs/compositions/job_runtime_delivery")
        .display()
        .to_string();

    let missing = collect_drift_mismatches(dir.path(), &selection).expect("missing drift");
    assert!(
        !missing.is_empty(),
        "fresh temp roots should surface missing machine workflow artifacts"
    );
    materialize_missing_coverage_anchors(&missing).expect("materialize coverage anchors");

    machine_codegen_at_root(dir.path(), &selection).expect("generate workflow artifacts");

    let mut clean = collect_drift_mismatches(dir.path(), &selection).expect("clean drift");
    clean.retain(|mismatch| {
        selected_workflow_mismatch(
            mismatch,
            &[&selected_machine_dir, &selected_composition_dir],
        ) && !mismatch.starts_with("production owner audit path for ")
            && !mismatch.starts_with("production owner schema relation for ")
            && !mismatch.starts_with("MobCommand::")
    });
    assert!(
        clean.is_empty(),
        "generated workflow artifacts should satisfy the anti-drift contract: {clean:#?}"
    );

    let machine_model = dir.path().join("specs/machines/runtime_delivery/model.tla");
    let composition_model = dir
        .path()
        .join("specs/compositions/job_runtime_delivery/model.tla");
    assert!(machine_model.exists(), "machine model should be generated");
    assert!(
        composition_model.exists(),
        "composition model should be generated"
    );

    #[cfg(feature = "machine-authority")]
    {
        // A changed optimized companion must require deliberate regeneration of
        // its committed digest, even though the original model/companion are intact.
        let optimized_manifest = dir
            .path()
            .join("specs/machines/runtime_delivery")
            .join(guard_prefix_artifacts::MANIFEST_NAME);
        let saved_manifest = fs::read(&optimized_manifest).expect("generated optimized manifest");
        let mut changed_manifest: serde_json::Value =
            serde_json::from_slice(&saved_manifest).expect("manifest JSON");
        changed_manifest["deep"]["output_companion_sha256"] = "corrupt".into();
        fs::write(
            &optimized_manifest,
            serde_json::to_vec_pretty(&changed_manifest).expect("JSON"),
        )
        .expect("corrupt only optimized expectation");
        let changed = collect_drift_mismatches(dir.path(), &selection).expect("optimized drift");
        assert!(
            changed.iter().any(|mismatch| {
                mismatch.contains(optimized_manifest.to_str().expect("manifest path"))
            }),
            "optimized-only corruption must fail the real drift gate: {changed:#?}"
        );
        fs::write(&optimized_manifest, saved_manifest).expect("restore manifest");
    }

    fs::write(&machine_model, "---- MODULE stale ----\n").expect("write stale model");
    let stale = collect_drift_mismatches(dir.path(), &selection).expect("stale drift");
    let stale = stale
        .into_iter()
        .filter(|mismatch| {
            selected_workflow_mismatch(
                mismatch,
                &[&selected_machine_dir, &selected_composition_dir],
            )
        })
        .collect::<Vec<_>>();
    assert!(
        stale.iter().any(|mismatch| mismatch.contains(
            machine_model
                .to_str()
                .expect("machine model path should be UTF-8")
        )),
        "editing a selected generated artifact should be caught by anti-drift checks: {stale:#?}"
    );
}

fn selected_workflow_mismatch(mismatch: &str, selected_dirs: &[&str]) -> bool {
    selected_dirs
        .iter()
        .any(|selected_dir| mismatch.contains(*selected_dir))
}

#[cfg(feature = "machine-authority")]
#[test]
fn skipped_composition_tlc_still_requires_ci_structural_invariants() {
    let schema = meerkat_machine_schema::canonical_composition_schemas()
        .into_iter()
        .find(|schema| schema.name.as_str() == "adaptive_mob_bundle")
        .expect("adaptive composition exists");
    let slug = composition_slug(&schema.name);
    let dir = tempdir().expect("tempdir");
    let composition_dir = dir.path().join("specs/compositions").join(&slug);
    fs::create_dir_all(&composition_dir).expect("create composition dir");

    fs::write(
        composition_dir.join("ci.cfg"),
        "SPECIFICATION Spec\nINVARIANTS\n  TRUE\n",
    )
    .expect("write incomplete cfg");
    let err = ensure_composition_ci_structural_invariants(dir.path(), &slug, &schema)
        .expect_err("missing structural invariants should fail closed");
    assert!(
        err.to_string().contains("omits structural invariants"),
        "unexpected error: {err:#}"
    );

    fs::write(
        composition_dir.join("ci.cfg"),
        render_composition_ci_cfg(&schema, false),
    )
    .expect("write generated cfg");
    ensure_composition_ci_structural_invariants(dir.path(), &slug, &schema)
        .expect("generated ci.cfg should include structural invariants");
}

#[cfg(feature = "machine-authority")]
fn canonical_witness(
    composition: &str,
    witness: &str,
) -> meerkat_machine_schema::CompositionWitness {
    meerkat_machine_schema::canonical_composition_schemas()
        .into_iter()
        .find(|schema| schema.name.as_str() == composition)
        .expect("composition exists")
        .witnesses
        .into_iter()
        .find(|candidate| candidate.name.as_str() == witness)
        .expect("witness exists")
}

#[cfg(feature = "machine-authority")]
fn witness_coverage_output(witness: &str, stutter_counts: Option<&str>) -> String {
    let mut output = String::from(
        "<WitnessInit_x line 1, col 1 to line 1, col 9 of module model>: 3:3\n\
         <DeliverQueuedRoute line 2, col 1 to line 2, col 18 of module model>: 2:6\n",
    );
    if let Some(counts) = stutter_counts {
        output.push_str(&format!(
            "<{} line 3, col 1 to line 3, col 40 of module model>: {counts}\n",
            witness_satisfied_stutter_operator_name(witness)
        ));
    }
    output
}

#[cfg(feature = "machine-authority")]
#[test]
fn witness_exit_zero_without_completion_fails_closed() {
    let witness = canonical_witness("job_runtime_delivery", "runtime_delivery_first_commit");
    let name = witness.name.as_str();

    // Satisfied stutter generated states: the script completed.
    let completed = parse_tlc_coverage(&witness_coverage_output(name, Some("0:27")));
    ensure_witness_completed("job_runtime_delivery", &witness, &completed)
        .expect("a completed witness passes");

    // Truncated or stuck run: TLC can exit 0 but the stutter never fires.
    let truncated = parse_tlc_coverage(&witness_coverage_output(name, Some("0:0")));
    let err = ensure_witness_completed("job_runtime_delivery", &witness, &truncated)
        .expect_err("an incomplete witness must fail");
    assert!(err.to_string().contains("never completed"), "{err:#}");

    // No coverage line for the completion action: fail closed.
    let missing = parse_tlc_coverage(&witness_coverage_output(name, None));
    let err = ensure_witness_completed("job_runtime_delivery", &witness, &missing)
        .expect_err("missing completion coverage must fail");
    assert!(err.to_string().contains("cannot be proven"), "{err:#}");
}

#[cfg(feature = "machine-authority")]
#[test]
fn vacuous_witness_fails_even_when_tlc_reports_activity() {
    // The canonical catalog no longer carries vacuous witnesses (#1362
    // scripted or removed every one), so build one: a real witness with its
    // script and every expectation cleared, exactly the old
    // `witness(name, &[])` placeholder shape.
    let mut witness = canonical_witness("schedule_bundle", "pause_resume_without_revision");
    witness.preload_inputs.clear();
    witness.expected_routes.clear();
    witness.expected_scheduler_rules.clear();
    witness.expected_states.clear();
    witness.expected_transitions.clear();
    witness.expected_transition_order.clear();
    assert!(witness_declares_no_conditions(&witness));
    let coverage = parse_tlc_coverage(&witness_coverage_output(witness.name.as_str(), Some("1:1")));
    let err = ensure_witness_completed("schedule_bundle", &witness, &coverage)
        .expect_err("a witness that declares nothing must fail");
    assert!(err.to_string().contains("vacuous"), "{err:#}");
}

#[cfg(feature = "machine-authority")]
#[test]
fn canonical_composition_witnesses_are_not_vacuous() {
    // A witness with no script and no expectations "passes" TLC while proving
    // nothing; the harness fails it. Keep the catalog free of them so a
    // placeholder cannot reappear unnoticed in a lane that skips TLC.
    let vacuous = meerkat_machine_schema::canonical_composition_schemas()
        .into_iter()
        .flat_map(|schema| {
            let name = schema.name.to_string();
            schema
                .witnesses
                .into_iter()
                .filter(witness_declares_no_conditions)
                .map(move |witness| format!("{name}/{}", witness.name))
        })
        .collect::<Vec<_>>();
    assert!(
        vacuous.is_empty(),
        "vacuous canonical witnesses: {vacuous:?}"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn witness_completion_operator_names_match_checked_in_models() {
    let root = repo_root().expect("repo root");
    for schema in meerkat_machine_schema::canonical_composition_schemas() {
        if schema.witnesses.is_empty() {
            continue;
        }
        let slug = composition_slug(&schema.name);
        let model = fs::read_to_string(composition_model_path(&root, &slug)).expect("read model");
        for witness in &schema.witnesses {
            let operator = witness_satisfied_stutter_operator_name(witness.name.as_str());
            let body = model
                .split(&format!("\n{operator} ==\n"))
                .nth(1)
                .and_then(|tail| tail.split("\n\n").next())
                .unwrap_or_else(|| panic!("{slug}: checked-in model defines no {operator}"));
            // The harness's vacuity rule must agree with codegen: a witness
            // that declares nothing renders an always-disabled stutter.
            assert_eq!(
                body.trim() == "/\\ FALSE",
                witness_declares_no_conditions(witness),
                "{slug}: {operator} body disagrees with the vacuity rule:\n{body}"
            );
        }
    }
}

#[cfg(all(unix, feature = "machine-authority"))]
#[test]
fn capped_tlc_run_is_killed_and_reported_incomplete() {
    let started = std::time::Instant::now();
    let run = run_tlc_with_cap(
        std::process::Command::new("sleep").arg("30"),
        std::time::Duration::from_secs(1),
    )
    .expect("spawn sleep");
    assert!(
        run.status.is_none(),
        "a run past its cap has no exit status"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the cap must kill the child, not wait for it"
    );

    let finished = run_tlc_with_cap(
        std::process::Command::new("sh").args(["-c", "echo done; exit 11"]),
        std::time::Duration::from_secs(30),
    )
    .expect("spawn sh");
    assert_eq!(finished.status.and_then(|status| status.code()), Some(11));
    assert_eq!(String::from_utf8_lossy(&finished.stdout).trim(), "done");

    let incomplete = TlcRunError::Incomplete {
        slug: "meerkat_mob_seam".into(),
        config: "ci.cfg".into(),
        cap_secs: 900,
    };
    assert!(incomplete.to_string().contains("TLC INCOMPLETE"));
    assert!(incomplete.to_string().contains("not a pass"));
}

#[cfg(feature = "machine-authority")]
#[test]
fn deep_coverage_credits_transitions_tlc_reports_as_next_disjuncts() {
    // work_attention_lifecycle shape: PauseActive binds a state-dependent set,
    // so TLC reports it as a Next disjunct, while ClassifyEligibilityActive is
    // split and named directly.
    let model = [
        "Next ==",
        "    \\/ \\E expected_revision \\in {revision} : \\E until_utc_ms \\in OptionU64Values : PauseActive(expected_revision, until_utc_ms)",
        "    \\/ \\E expected_revision \\in {revision} : ResumePaused(expected_revision)",
    ]
    .join("\n");
    let output = "\
<ClassifyEligibilityActive line 137, col 1 to line 137, col 37 of module model>: 27:111
<Next line 1, col 1 to line 1, col 4 of module model (2 8 2 127)>: 4:148
<Next line 1, col 1 to line 1, col 4 of module model (3 8 3 76)>: 0:0
";
    let coverage = parse_tlc_coverage_with_model(output, &model);
    let counts = |name: &str| coverage.counts_by_operator.get(name).map(|c| c.evaluations);
    assert_eq!(counts("ClassifyEligibilityActive"), Some(111));
    assert_eq!(
        counts("PauseActive"),
        Some(148),
        "a fired disjunct is credited"
    );
    assert_eq!(
        counts("ResumePaused"),
        Some(0),
        "an unfired disjunct stays zero-hit"
    );
    // Without the model the disjunct counts are not attributed at all.
    assert_eq!(
        parse_tlc_coverage(output)
            .counts_by_operator
            .get("PauseActive")
            .map(|c| c.evaluations),
        None
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn tlc_lane_script_heap_floor_matches_the_xtask_floor() {
    let root = repo_root().expect("repo root");
    let script = fs::read_to_string(root.join("crates/xtask/tests/machine_verify_all_tlc_test.sh"))
        .expect("read lane script");
    let expected = format!("\nmin_heap_mb_per_job={MIN_HEAP_MB_PER_PARALLEL_JOB}\n");
    assert!(
        script.contains(&expected),
        "the lane script's audit heap floor must equal MIN_HEAP_MB_PER_PARALLEL_JOB ({MIN_HEAP_MB_PER_PARALLEL_JOB} MiB)"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn tlc_lane_budget_split_never_exceeds_the_total_worker_budget() {
    let budget = |workers: usize| TlcRunBudget {
        workers,
        cap: std::time::Duration::from_mins(15),
        gc_threads: None,
        heap_mb: None,
    };
    // A 4-worker budget (or less) runs sequentially with the JVM defaults,
    // exactly as before.
    for workers in [1, 2, 4, 7] {
        let (concurrency, job) = budget(workers).split_for_jobs_with_heap(30, None);
        assert_eq!(concurrency, 1, "workers={workers}");
        assert_eq!(job.workers, workers);
        assert!(job.gc_threads.is_none() && job.heap_mb.is_none());
    }
    for (workers, jobs) in [(8, 30), (10, 30), (16, 30), (192, 35), (192, 3)] {
        let (concurrency, job) = budget(workers).split_for_jobs_with_heap(jobs, None);
        assert!(concurrency >= 1 && concurrency <= jobs, "workers={workers}");
        assert!(
            concurrency * job.workers <= workers,
            "workers={workers}: {concurrency} x {} exceeds the budget",
            job.workers
        );
        assert!(job.workers >= MIN_WORKERS_PER_PARALLEL_JOB.min(workers));
        if concurrency > 1 {
            assert_eq!(
                job.gc_threads,
                Some(job.workers),
                "GC threads follow workers"
            );
        }
    }
    assert_eq!(budget(8).split_for_jobs_with_heap(30, None).0, 2);
    assert_eq!(budget(192).split_for_jobs_with_heap(3, None).0, 3);

    // The heap budget also bounds concurrency: every concurrent JVM gets at
    // least MIN_HEAP_MB_PER_PARALLEL_JOB, so a small machine runs fewer jobs.
    let floor = MIN_HEAP_MB_PER_PARALLEL_JOB;
    let (concurrency, job) = budget(16).split_for_jobs_with_heap(30, Some(2 * floor));
    assert_eq!(concurrency, 2);
    assert_eq!(job.heap_mb, Some(floor));
    let (concurrency, job) = budget(16).split_for_jobs_with_heap(30, Some(floor / 2));
    assert_eq!(
        concurrency, 1,
        "below one floor share the lane runs sequentially"
    );
    assert_eq!(
        job.heap_mb,
        Some(floor / 2),
        "a lone JVM gets the whole budget"
    );
    assert!(
        job.gc_threads.is_none(),
        "a lone JVM keeps the default GC threads"
    );
    let (concurrency, job) = budget(192).split_for_jobs_with_heap(35, Some(100 * floor));
    assert_eq!(
        concurrency, MAX_CONCURRENT_TLC_JOBS,
        "a large budget runs at most MAX_CONCURRENT_TLC_JOBS JVMs, each with more workers"
    );
    assert_eq!(job.workers, 192 / MAX_CONCURRENT_TLC_JOBS);
    assert!(job.heap_mb.is_some_and(|mb| mb >= floor));
}

#[cfg(feature = "machine-authority")]
#[test]
fn tlc_lane_jobs_report_in_lane_order_and_failures_do_not_cancel_others() {
    let jobs = (0..6).map(LaneJob::Machine).collect::<Vec<_>>();
    let results = run_lane_jobs(&jobs, 3, |job| {
        let LaneJob::Machine(index) = *job else {
            unreachable!("machine jobs only")
        };
        // Earlier jobs finish later, so completion order is reversed.
        std::thread::sleep(std::time::Duration::from_millis(30 * (6 - index as u64)));
        LaneJobResult {
            output: format!("job {index}\n"),
            coverage: if index == 1 {
                Err(anyhow::anyhow!("job 1 failed"))
            } else {
                Ok(None)
            },
        }
    });
    let outputs = results
        .iter()
        .map(|r| r.output.as_str())
        .collect::<String>();
    assert_eq!(outputs, "job 0\njob 1\njob 2\njob 3\njob 4\njob 5\n");
    assert!(results[1].coverage.is_err());
    assert_eq!(results.iter().filter(|r| r.coverage.is_ok()).count(), 5);
}

#[cfg(feature = "machine-authority")]
#[test]
fn witness_model_pruning_keeps_exactly_the_reachable_definitions() {
    let module = [
        "---- MODULE model ----",
        "EXTENDS TLC, Naturals",
        "CONSTANTS StringValues, SampleValues",
        "VARIABLES x, y",
        "vars == << x, y >>",
        "Helper(a) == a + 1",
        "Unused == 42",
        "RECURSIVE Walk(_)",
        "Walk(s) == IF s = {} THEN 0 ELSE Walk(s \\ {CHOOSE e \\in s : TRUE})",
        "RECURSIVE Orphan(_)",
        "Orphan(s) == Orphan(s)",
        "Big == {",
        "  Helper(1),",
        "  Walk({})",
        "}",
        "Init == x = 0 /\\ y = 0",
        "Step == x' = Helper(x) /\\ y' = Big",
        "Spec == Init /\\ [][Step]_vars",
        "SampleValuesWitness == {1}",
        "Inv == x >= 0",
        "Never == Unused = 0",
        "Assumed == TRUE",
        "ASSUME Assumed",
        "THEOREM Spec => []Never",
        "====",
    ]
    .join("\n");
    let cfg = "SPECIFICATION Spec\nCONSTANTS\n  StringValues = {\"a\"}\n  SampleValues <- SampleValuesWitness\nINVARIANTS\n  Inv\n";
    let pruned = prune_tla_module_for_cfg(&module, cfg);
    for kept in [
        "---- MODULE model ----",
        "EXTENDS TLC, Naturals",
        "VARIABLES x, y",
        "vars ==",
        "Helper(a) ==",
        "RECURSIVE Walk(_)",
        "Walk(s) ==",
        "  Walk({})",
        "}",
        "Spec ==",
        "SampleValuesWitness ==",
        "Inv ==",
        "Assumed ==",
        "ASSUME Assumed",
        "====",
    ] {
        assert!(
            pruned.contains(kept),
            "pruned module lost `{kept}`:\n{pruned}"
        );
    }
    for dropped in ["Unused ==", "Never ==", "THEOREM", "Orphan"] {
        assert!(
            !pruned.contains(dropped),
            "pruned module kept `{dropped}`:\n{pruned}"
        );
    }
}

// Index the exact `\n{operator} ==` text checked below, independently of
// the pruner's parser. A cfg operator here never contains a space, so the
// first " ==" on each line suffices. The module header has no leading LF.
#[cfg(feature = "machine-authority")]
fn witness_root_names(module: &str) -> BTreeSet<&str> {
    module
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(" ==").map(|(name, _)| name))
        .collect()
}

#[cfg(feature = "machine-authority")]
#[test]
fn witness_model_pruning_root_index_matches_literal_lookups() {
    let module = "Header == TRUE\nRoot == x == y\r\nLongRoot == FALSE\n  Nested == x\nParam(x) == y\nLast == TRUE";
    let names = witness_root_names(module);
    for name in [
        "Header", "Root", "Long", "LongRoot", "Nested", "Param", "Last", "Absent",
    ] {
        assert_eq!(
            names.contains(name),
            module.contains(&format!("\n{name} ==")),
            "{name}"
        );
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn witness_model_pruning_keeps_every_cfg_root_of_every_canonical_witness() {
    let root = repo_root().expect("repo root");
    for schema in meerkat_machine_schema::canonical_composition_schemas() {
        if schema.witnesses.is_empty() {
            continue;
        }
        let slug = composition_slug(&schema.name);
        let model = fs::read_to_string(composition_model_path(&root, &slug)).expect("read model");
        // A single composition can have hundreds of roots in each of
        // several witnesses. Scan each full and pruned module just once.
        let full_roots = witness_root_names(&model);
        for witness in &schema.witnesses {
            let cfg_path = composition_witness_path(&root, &slug, witness.name.as_str());
            let cfg = fs::read_to_string(&cfg_path).expect("read witness cfg");
            let pruned = prune_tla_module_for_cfg(&model, &cfg);
            assert!(pruned.len() <= model.len());
            assert!(
                pruned.trim_end().ends_with("===="),
                "{slug}/{}",
                witness.name
            );
            let pruned_roots = witness_root_names(&pruned);
            for line in cfg.lines().map(str::trim) {
                let operator = line.split("<-").nth(1).map(str::trim).unwrap_or(line);
                if operator.is_empty()
                    || operator.contains(' ')
                    || operator
                        .chars()
                        .next()
                        .is_none_or(|c| !c.is_ascii_alphabetic())
                {
                    continue;
                }
                if full_roots.contains(operator) {
                    assert!(
                        pruned_roots.contains(operator),
                        "{slug}/{}: pruning dropped cfg root {operator}",
                        witness.name
                    );
                }
            }
        }
    }
}

fn materialize_missing_coverage_anchors(mismatches: &[String]) -> anyhow::Result<()> {
    for mismatch in mismatches {
        let Some((_, rest)) = mismatch.split_once("coverage anchor ") else {
            continue;
        };
        let Some((path, _)) = rest.split_once(" for ") else {
            continue;
        };
        let path = std::path::Path::new(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, "// coverage anchor fixture\n")?;
    }
    Ok(())
}

#[cfg(feature = "machine-authority")]
#[test]
fn tlc_dot_parser_reads_snapshot_nodes_and_action_labels() {
    let dot = r#"
strict digraph DiskGraph {
nodesep=0.35;
subgraph cluster_graph {
color="white";
1 [label="phase = \"Idle\"\nmodel_step_count = 0",style = filled]
1 -> 2 [label="StepUp",color="black",fontcolor="black"];
2 [label="phase = \"Running\"\nmodel_step_count = 1"];
2 -> 1 [label="StepDown",color="black",fontcolor="black"];
}
}
"#;

    let graph = parse_tlc_dot_graph(dot).expect("parse DOT graph");
    assert_eq!(graph.states.len(), 2);
    assert_eq!(graph.edges.len(), 2);
    assert_eq!(graph.initial_states.len(), 1);
    assert_eq!(graph.states[0].phase.as_deref(), Some("Idle"));
}

#[cfg(feature = "machine-authority")]
#[test]
fn parse_tlc_graph_stats_extracts_generated_distinct_and_depth() {
    let stats = parse_tlc_graph_stats(
        r"
Verifying machine MeerkatMachine
123 states generated, 45 distinct states found, 0 states left on queue.
The depth of the complete state graph search is 9.
",
    );

    assert_eq!(stats.generated_states, Some(123));
    assert_eq!(stats.distinct_states, Some(45));
    assert_eq!(stats.depth, Some(9));
}

#[cfg(feature = "machine-authority")]
#[test]
fn hopcroft_refinement_merges_terminally_equivalent_states_without_observation() {
    let dot = r#"
strict digraph DiskGraph {
nodesep=0.35;
subgraph cluster_graph {
color="white";
1 [label="phase = \"Idle\"\nmodel_step_count = 0",style = filled]
1 -> 2 [label="Tick",color="black",fontcolor="black"];
1 -> 3 [label="Tick",color="black",fontcolor="black"];
2 [label="phase = \"LeftTerminal\"\nmodel_step_count = 1"];
3 [label="phase = \"RightTerminal\"\nmodel_step_count = 1"];
}
}
"#;

    let graph = parse_tlc_dot_graph(dot).expect("parse DOT graph");
    let quotient = hopcroft_partition_refinement(&graph, HopcroftObservation::None);
    assert_eq!(quotient.blocks.len(), 2);

    let terminal_blocks = quotient
        .blocks
        .iter()
        .find(|members| members.len() == 2)
        .expect("terminal states merged");
    let phases = terminal_blocks
        .iter()
        .filter_map(|state_idx| graph.states[*state_idx].phase.as_deref())
        .collect::<Vec<_>>();
    assert!(phases.contains(&"LeftTerminal"));
    assert!(phases.contains(&"RightTerminal"));
}

#[cfg(feature = "machine-authority")]
#[test]
fn phase_observation_prevents_cross_phase_merges() {
    let dot = r#"
strict digraph DiskGraph {
nodesep=0.35;
subgraph cluster_graph {
color="white";
1 [label="phase = \"Idle\"\nmodel_step_count = 0",style = filled]
2 [label="phase = \"Running\"\nmodel_step_count = 0"];
}
}
"#;

    let graph = parse_tlc_dot_graph(dot).expect("parse DOT graph");
    let quotient = hopcroft_partition_refinement(&graph, HopcroftObservation::Phase);
    assert_eq!(quotient.blocks.len(), 2);
}

#[cfg(feature = "machine-authority")]
#[test]
fn field_observation_modes_support_only_and_all_except() {
    let dot = r#"
strict digraph DiskGraph {
nodesep=0.35;
subgraph cluster_graph {
color="white";
1 [label="/\\ phase = \"Idle\"\n/\\ x = 0\n/\\ y = 7\n/\\ model_step_count = 0",style = filled]
2 [label="/\\ phase = \"Idle\"\n/\\ x = 1\n/\\ y = 7\n/\\ model_step_count = 0"];
}
}
"#;

    let graph = parse_tlc_dot_graph(dot).expect("parse DOT graph");
    let only_x = hopcroft_partition_refinement_with_spec(
        &graph,
        &HopcroftObservationSpec::Fields(BTreeSet::from([String::from("x")])),
    );
    let all_except_x = hopcroft_partition_refinement_with_spec(
        &graph,
        &HopcroftObservationSpec::AllExceptFields(BTreeSet::from([String::from("x")])),
    );

    assert_eq!(
        only_x.blocks.len(),
        2,
        "x alone should distinguish the states"
    );
    assert_eq!(
        all_except_x.blocks.len(),
        1,
        "removing x should collapse the states because y is identical"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn largest_mixed_block_projection_reports_distinct_field_partitions() {
    let dot = r#"
strict digraph DiskGraph {
nodesep=0.35;
subgraph cluster_graph {
color="white";
1 [label="/\\ phase = \"Idle\"\n/\\ x = 0\n/\\ y = \"left\"\n/\\ model_step_count = 0",style = filled]
2 [label="/\\ phase = \"Running\"\n/\\ x = 0\n/\\ y = \"right\"\n/\\ model_step_count = 0"];
3 [label="/\\ phase = \"Stopped\"\n/\\ x = 1\n/\\ y = \"right\"\n/\\ model_step_count = 0"];
4 [label="/\\ phase = \"Retired\"\n/\\ x = 1\n/\\ y = \"right\"\n/\\ model_step_count = 0"];
}
}
"#;

    let graph = parse_tlc_dot_graph(dot).expect("parse DOT graph");
    let quotient = hopcroft_partition_refinement(&graph, HopcroftObservation::None);
    let mixed_phase_blocks = quotient
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(block_id, members)| {
            let summary = summarize_hopcroft_block(block_id, members, &graph, &quotient);
            (summary.phases.len() > 1).then_some(summary)
        })
        .collect::<Vec<_>>();

    let projection = summarize_largest_mixed_phase_block_field_projection(
        &graph,
        &quotient,
        &mixed_phase_blocks,
    )
    .expect("mixed block projection");

    assert_eq!(projection.size, 4);
    assert_eq!(projection.field_count, 2);
    assert_eq!(projection.distinct_tuples, 3);
    assert_eq!(projection.phase_overlay_tuple_count, 1);
    assert_eq!(projection.max_phases_per_tuple, 2);

    let x = projection
        .fields
        .iter()
        .find(|field| field.field == "x")
        .expect("x projection");
    assert_eq!(x.distinct_values, 2);
    assert_eq!(x.largest_bucket_size, 2);
    assert_eq!(x.top_values.len(), 2);

    let y = projection
        .fields
        .iter()
        .find(|field| field.field == "y")
        .expect("y projection");
    assert_eq!(y.distinct_values, 2);
    assert_eq!(y.largest_bucket_size, 3);
    assert_eq!(y.top_values[0].count, 3);
}

#[cfg(feature = "machine-authority")]
#[test]
fn schema_input_rows_classify_same_left_only_and_different_surfaces() {
    use meerkat_machine_schema::TriggerMatch;
    use meerkat_machine_schema::identity::{
        EnumVariantId, FieldId, InputVariantId, MachineId, PhaseId, TransitionId,
    };

    fn vid(s: &str) -> EnumVariantId {
        EnumVariantId::parse(s).expect("valid enum variant slug")
    }
    fn pid(s: &str) -> PhaseId {
        PhaseId::parse(s).expect("valid phase slug")
    }
    fn tid(s: &str) -> TransitionId {
        TransitionId::parse(s).expect("valid transition slug")
    }
    fn ivid(s: &str) -> InputVariantId {
        InputVariantId::parse(s).expect("valid input variant slug")
    }
    let _: Option<FieldId> = None;

    let schema = MachineSchema {
        machine: MachineId::parse("TestMachine").expect("valid machine slug"),
        version: 1,
        rust: RustBinding {
            crate_name: "test".into(),
            module: "test".into(),
        },
        state: StateSchema {
            phase: EnumSchema {
                name: "Phase".into(),
                variants: vec![
                    VariantSchema {
                        name: vid("Idle"),
                        fields: vec![],
                    },
                    VariantSchema {
                        name: vid("Attached"),
                        fields: vec![],
                    },
                    VariantSchema {
                        name: vid("Running"),
                        fields: vec![],
                    },
                    VariantSchema {
                        name: vid("Stopped"),
                        fields: vec![],
                    },
                ],
            },
            fields: vec![],
            init: InitSchema {
                phase: pid("Idle"),
                fields: vec![],
            },
            terminal_phases: vec![pid("Stopped")],
        },
        inputs: EnumSchema {
            name: "Input".into(),
            variants: vec![
                VariantSchema {
                    name: vid("Ping"),
                    fields: vec![],
                },
                VariantSchema {
                    name: vid("Start"),
                    fields: vec![],
                },
                VariantSchema {
                    name: vid("Retire"),
                    fields: vec![],
                },
            ],
        },
        surface_only_inputs: vec![],
        runtime_internal_inputs: vec![],
        tlc_representative_inputs: vec![],
        signals: EnumSchema {
            name: "Signal".into(),
            variants: vec![],
        },
        effects: EnumSchema {
            name: "Effect".into(),
            variants: vec![],
        },
        helpers: vec![],
        derived: vec![],
        invariants: vec![],
        transitions: vec![
            TransitionSchema {
                name: tid("PingIdle"),
                from: vec![pid("Idle")],
                on: TriggerMatch::Input {
                    variant: ivid("Ping"),
                    bindings: vec![],
                },
                guards: vec![],
                updates: vec![],
                to: pid("Idle"),
                emit: vec![],
            },
            TransitionSchema {
                name: tid("PingAttached"),
                from: vec![pid("Attached")],
                on: TriggerMatch::Input {
                    variant: ivid("Ping"),
                    bindings: vec![],
                },
                guards: vec![],
                updates: vec![],
                to: pid("Idle"),
                emit: vec![],
            },
            TransitionSchema {
                name: tid("StartIdle"),
                from: vec![pid("Idle")],
                on: TriggerMatch::Input {
                    variant: ivid("Start"),
                    bindings: vec![],
                },
                guards: vec![],
                updates: vec![],
                to: pid("Running"),
                emit: vec![],
            },
            TransitionSchema {
                name: tid("RetireIdle"),
                from: vec![pid("Idle")],
                on: TriggerMatch::Input {
                    variant: ivid("Retire"),
                    bindings: vec![],
                },
                guards: vec![],
                updates: vec![],
                to: pid("Idle"),
                emit: vec![],
            },
            TransitionSchema {
                name: tid("RetireAttached"),
                from: vec![pid("Attached")],
                on: TriggerMatch::Input {
                    variant: ivid("Retire"),
                    bindings: vec![],
                },
                guards: vec![],
                updates: vec![],
                to: pid("Stopped"),
                emit: vec![],
            },
        ],
        command_plans: vec![],
        effect_dispositions: vec![],
        ci_step_limit: None,
        tlc_model: None,
        deep_domain_overrides: Default::default(),
        input_field_domains: Default::default(),
        named_types: vec![],
    };

    let rows = schema_input_rows_for_pair(&schema, "Idle", "Attached");
    let by_input = rows
        .into_iter()
        .map(|row| (row.input_variant.clone(), row))
        .collect::<std::collections::BTreeMap<_, _>>();

    assert!(matches!(
        by_input["Ping"].classification,
        HopcroftSchemaInputClassification::SameSurface
    ));
    assert!(matches!(
        by_input["Start"].classification,
        HopcroftSchemaInputClassification::LeftOnly
    ));
    assert!(matches!(
        by_input["Retire"].classification,
        HopcroftSchemaInputClassification::DifferentSurface
    ));
}

#[cfg(feature = "machine-authority")]
fn peer_terminal_projection_mismatches(source: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).expect("parse projection fixture");
    let mut visitor =
        PeerResponseTerminalProjectionVisitor::new("crates/meerkat-runtime/src/accept.rs");
    visitor.visit_file(&parsed);
    visitor.mismatches
}

#[cfg(feature = "machine-authority")]
#[test]
fn peer_terminal_projection_flags_construction_string_and_call_via_ast() {
    let flagged = peer_terminal_projection_mismatches(
        r#"
        fn build() {
            let _proj = PeerConversationProjection::ResponseTerminal { id: 1 };
            let _key = peer_response_terminal_context_key(route, correlation);
            let _notice = "[SYSTEM NOTICE][PEER_RESPONSE_TERMINAL] done";
        }
    "#,
    );
    assert_eq!(
        flagged.len(),
        3,
        "all three banned shapes must flag: {flagged:#?}"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn peer_terminal_projection_ignores_names_in_comments_and_unrelated_calls() {
    // The banned names appear only in a comment and in an unrelated call/path;
    // the AST carries no banned construction/call/string, so nothing flags.
    let clean = peer_terminal_projection_mismatches(
        r"
        fn build() {
            // PeerConversationProjection::ResponseTerminal is gone; context key too
            let _ = some_other_module::peer_response_terminal_context_key_helper_doc();
            let _ = PeerConversationProjection::Streaming { id: 1 };
        }
    ",
    );
    assert!(
        clean.is_empty(),
        "comment/unrelated mentions must not flag: {clean:#?}"
    );
}

#[cfg(feature = "machine-authority")]
fn peer_terminal_shell_mismatches(source: &str) -> Vec<String> {
    let parsed = syn::parse_file(source).expect("parse shell fixture");
    let mut visitor =
        PeerResponseTerminalShellVisitor::new("crates/meerkat-rpc/src/session_runtime.rs");
    visitor.visit_file(&parsed);
    visitor.mismatches
}

#[cfg(feature = "machine-authority")]
#[test]
fn peer_terminal_shell_flags_pub_identity_bus_and_peer_name_projection() {
    let flagged = peer_terminal_shell_mismatches(
        r"
        pub struct ShellBus {
            pub peer_name: PeerName,
        }
        fn project(peer_name: &PeerName) {
            let _ = PeerResponseTerminalRouteIdentity::parse(peer_name);
            let _ = peer_response_terminal_input(&peer_name, status);
        }
    ",
    );
    assert_eq!(
        flagged.len(),
        3,
        "field + two projections must flag: {flagged:#?}"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn peer_terminal_shell_allows_enum_variant_carrier_and_typed_facts() {
    // An enum-variant `peer_name: PeerName` carrier is an allowed shape, and a
    // call that passes typed facts (not `peer_name`) is not a projection.
    let clean = peer_terminal_shell_mismatches(
        r"
        pub enum WirePersistedInput {
            PeerMessage { peer_name: PeerName },
        }
        fn admit(peer_id: PeerId, request_id: PeerCorrelationId) {
            let _ = peer_response_terminal_input(peer_id, None, request_id, status, result);
        }
    ",
    );
    assert!(
        clean.is_empty(),
        "enum carrier + typed-fact call must not flag: {clean:#?}"
    );
}

// ─── AST-level Mob catalog command gate (replaces window/token scanning) ─────

#[cfg(feature = "machine-authority")]
fn mob_gate_check(source: &str, spec: MobCatalogCommandGateSpec) -> bool {
    let parsed = parse_production_file(source).expect("test source parses");
    mob_catalog_command_gate_is_fail_closed(&parsed, spec)
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_accepts_try_propagated_admission() {
    let gated = mob_gate_check(
        r#"
        impl Actor {
            async fn handle_cancel_flow(&mut self, run_id: RunId) -> Result<(), MobError> {
                self.apply_command_admission(
                    mob_dsl::MobMachineInput::CancelFlow {
                        run_id: mob_dsl::RunId::from(run_id.to_string()),
                    },
                    MobState::Running,
                    "cancel_flow",
                )?;
                Ok(())
            }
        }
    "#,
        MobCatalogCommandGateSpec {
            input: "CancelFlow",
            scope: MobCatalogCommandGateScope::Function("handle_cancel_flow"),
        },
    );
    assert!(gated, "`?`-propagated admission must satisfy the gate");
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_accepts_map_err_chained_admission_in_command_arm() {
    let gated = mob_gate_check(
        r#"
        impl Actor {
            async fn run(&mut self) {
                match command {
                    MobCommand::SetSpawnPolicy { policy, reply_tx } => {
                        let enabled = policy.is_some();
                        let result = self
                            .apply_dsl_input(
                                mob_dsl::MobMachineInput::SetSpawnPolicy { enabled },
                                "set_spawn_policy",
                            )
                            .map_err(|error| MobError::Internal(error.to_string()));
                        let _ = reply_tx.send(result);
                    }
                    _ => {}
                }
            }
        }
    "#,
        MobCatalogCommandGateSpec {
            input: "SetSpawnPolicy",
            scope: MobCatalogCommandGateScope::CommandArm("SetSpawnPolicy"),
        },
    );
    assert!(
        gated,
        "map_err-propagated admission in the arm must satisfy the gate"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_accepts_macro_asserted_variable_input() {
    // handle_run_flow shape: the input is built elsewhere, structurally
    // asserted to be the variant via `debug_assert!(matches!(..))`, and the
    // asserted local is what flows into the gate seam.
    let gated = mob_gate_check(
        r#"
        impl Actor {
            async fn handle_run_flow(&mut self) -> Result<RunId, MobError> {
                let run_flow = MobRun::run_flow_input(&run_id, &config)?;
                debug_assert!(matches!(run_flow, mob_dsl::MobMachineInput::RunFlow { .. }));
                let prepared = self
                    .prepare_dsl_input(run_flow.clone(), "run_flow")
                    .map_err(|_| self.invalid_transition_to(MobState::Running))?;
                self.commit_prepared_dsl_input(prepared)?;
                Ok(run_id)
            }
        }
    "#,
        MobCatalogCommandGateSpec {
            input: "RunFlow",
            scope: MobCatalogCommandGateScope::Function("handle_run_flow"),
        },
    );
    assert!(
        gated,
        "macro-asserted local flowing into the gate seam must satisfy the gate"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_rejects_discarded_admission_result() {
    let gated = mob_gate_check(
        r#"
        impl Actor {
            async fn handle_force_cancel(&mut self, id: MeerkatId) -> Result<(), MobError> {
                let _ = self.apply_dsl_input(
                    mob_dsl::MobMachineInput::ForceCancel { agent_identity: id },
                    "force_cancel",
                );
                self.do_the_cancel(id).await?;
                Ok(())
            }
        }
    "#,
        MobCatalogCommandGateSpec {
            input: "ForceCancel",
            scope: MobCatalogCommandGateScope::Function("handle_force_cancel"),
        },
    );
    assert!(!gated, "a discarded admission result must fail the gate");
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_rejects_unrelated_try_in_scope() {
    // The retired window scanner accepted any `?` within ±N lines of the
    // input token. The AST gate requires the `?` (or map_err) to sit on the
    // admission call itself.
    let gated = mob_gate_check(
        r#"
        impl Actor {
            async fn handle_cancel_flow(&mut self, run_id: RunId) -> Result<(), MobError> {
                let outcome = self.apply_dsl_input(
                    mob_dsl::MobMachineInput::CancelFlow { run_id },
                    "cancel_flow",
                );
                self.unrelated_io().await?;
                tracing::debug!(?outcome, "admission outcome ignored");
                Ok(())
            }
        }
    "#,
        MobCatalogCommandGateSpec {
            input: "CancelFlow",
            scope: MobCatalogCommandGateScope::Function("handle_cancel_flow"),
        },
    );
    assert!(
        !gated,
        "a `?` on an unrelated call must not satisfy the gate"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_catalog_gate_rejects_missing_scope() {
    let gated = mob_gate_check(
        r"
        impl Actor {
            async fn some_other_fn(&mut self) {}
        }
    ",
        MobCatalogCommandGateSpec {
            input: "RunFlow",
            scope: MobCatalogCommandGateScope::Function("handle_run_flow"),
        },
    );
    assert!(!gated, "a missing scope must fail closed");
}

// machines_test_support.rs stands in for machines.rs without the
// machine-authority feature and includes this file too; the merge helper
// lives only in machines.rs.
#[cfg(feature = "machine-authority")]
#[test]
fn jdk_java_options_mirror_the_tlc_stack_flag_for_the_launcher_main_thread() {
    // The launcher sizes TLC's main thread from JDK_JAVA_OPTIONS, not from
    // JAVA_TOOL_OPTIONS, so the merged stack flag must appear there too.
    assert_eq!(
        super::merge_jdk_java_options("", "-Xss256m -XX:+UseParallelGC"),
        "-Xss256m"
    );
    // An explicit caller stack policy governs both layers.
    assert_eq!(
        super::merge_jdk_java_options("", "-Dmeerkat.sentinel=true -Xss8m"),
        "-Xss8m"
    );
    // Existing launcher options are preserved and never duplicated.
    assert_eq!(
        super::merge_jdk_java_options("-Dlauncher.flag=1", "-Xss256m"),
        "-Xss256m -Dlauncher.flag=1"
    );
    assert_eq!(
        super::merge_jdk_java_options("-Xss1g", "-Xss256m"),
        "-Xss1g"
    );
    // No stack flag anywhere still yields the canonical default.
    assert_eq!(
        super::merge_jdk_java_options("", "-XX:+UseParallelGC"),
        "-Xss256m"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn explicit_grant_model_requires_real_action_hits_in_both_profiles() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_grant_authority_machine();
    assert!(machine_requires_transition_coverage(
        &schema,
        VerifyProfile::Ci
    ));
    assert!(machine_requires_transition_coverage(
        &schema,
        VerifyProfile::Deep
    ));
    let mut complete = TlcCoverageSummary::default();
    for transition in &schema.transitions {
        complete.counts_by_operator.insert(
            transition.name.to_string(),
            TlcCoverageCounts {
                truth_hits: 1,
                evaluations: 1,
            },
        );
    }
    ensure_machine_transition_coverage(&schema, &complete).expect("every action generated a state");
    for transition in &schema.transitions {
        let mut missing = complete.clone();
        missing.counts_by_operator.remove(transition.name.as_str());
        assert!(ensure_machine_transition_coverage(&schema, &missing).is_err());
        missing
            .counts_by_operator
            .insert(transition.name.to_string(), TlcCoverageCounts::default());
        assert!(ensure_machine_transition_coverage(&schema, &missing).is_err());
    }
    // Only top-level generated-state counts matter; inner guard evaluations
    // cannot turn an action with no successor into coverage.
    let output = "<IssueChild line 1, col 1 to line 1, col 10 of module model>: 0:0\n  line 2, col 1 to line 2, col 20 of module model: 900\n";
    let guards_only = parse_tlc_coverage(output);
    assert!(ensure_machine_transition_coverage(&schema, &guards_only).is_err());
    let mut implicit = schema;
    implicit.tlc_model = None;
    assert!(!machine_requires_transition_coverage(
        &implicit,
        VerifyProfile::Ci
    ));
}

#[cfg(feature = "machine-authority")]
#[test]
fn composition_positive_coverage_requires_a_completing_witness_or_an_exploring_sweep() {
    // A completing witness alone is positive coverage, even with an init-only sweep.
    assert!(ensure_composition_positive_coverage("c", Some(1), 1).is_ok());
    // A main sweep that explores past its initial state alone is positive coverage.
    assert!(ensure_composition_positive_coverage("c", Some(753), 0).is_ok());
    // A skipped sweep with a completing witness is covered.
    assert!(ensure_composition_positive_coverage("c", None, 2).is_ok());
    // Init-only sweep and no completing witness: fails closed, naming the composition.
    let err = ensure_composition_positive_coverage("auth_lease_bundle", Some(1), 0)
        .expect_err("init-only sweep without witnesses has no coverage");
    let message = format!("{err:#}");
    assert!(message.contains("auth_lease_bundle"), "{message}");
    assert!(message.contains("only 1 distinct state"), "{message}");
    // A skipped sweep with no completing witness also fails closed.
    let err = ensure_composition_positive_coverage("broad", None, 0)
        .expect_err("skipped sweep without witnesses has no coverage");
    assert!(format!("{err:#}").contains("main sweep is skipped"));
}

#[cfg(feature = "machine-authority")]
#[test]
fn tlc_distinct_state_count_is_the_final_report() {
    let output = "\
Progress(2) at 2026-10-02: 10 states generated, 7 distinct states found, 3 states left on queue.
Model checking completed. No error has been found.
20,332,845 states generated, 10,339 distinct states found, 0 states left on queue.
";
    assert_eq!(parse_tlc_distinct_states(output), Some(10_339));
    assert_eq!(
        parse_tlc_distinct_states(
            "2 states generated, 1 distinct states found, 0 states left on queue."
        ),
        Some(1)
    );
    assert_eq!(
        parse_tlc_distinct_states("Error: Java ran out of memory."),
        None
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn composition_routes_must_all_fire() {
    let schema = meerkat_machine_schema::catalog::schedule_bundle_composition();
    let route_names = schema
        .routes
        .iter()
        .map(|route| route.name.as_str().to_owned())
        .collect::<BTreeSet<_>>();
    assert!(
        !route_names.is_empty(),
        "fixture composition declares routes"
    );
    // No coverage hit and no completed witness: every route is reported, by name.
    let err =
        ensure_composition_routes_fired(&schema, &TlcCoverageSummary::default(), &BTreeSet::new())
            .expect_err("unexercised routes must fail closed");
    let message = format!("{err:#}");
    for route in &route_names {
        assert!(
            message.contains(route.as_str()),
            "{route} missing from: {message}"
        );
    }
    // A completed witness declaring every route exercises them all.
    assert!(
        ensure_composition_routes_fired(&schema, &TlcCoverageSummary::default(), &route_names)
            .is_ok()
    );
    // Crediting all but one still fails on exactly that route.
    let mut partial = route_names;
    let missing = partial.pop_last().expect("at least one route");
    let message = format!(
        "{:#}",
        ensure_composition_routes_fired(&schema, &TlcCoverageSummary::default(), &partial)
            .expect_err("one unexercised route fails")
    );
    assert!(
        message.contains(&missing) && message.contains("1 of"),
        "{message}"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn companion_coverage_requires_checked_action_successors() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_grant_authority_machine();
    let wrappers = machine_exclusivity_transition_names(&schema).expect("companion names");
    use std::fmt::Write as _;
    let mut output = String::new();
    for name in wrappers.values() {
        writeln!(
            &mut output,
            "<{name} line 1, col 1 to line 1, col 10 of module exclusivity>: 1:3"
        )
        .expect("coverage line");
    }
    let mut complete = parse_tlc_coverage(&output);
    credit_machine_exclusivity_coverage(&schema, &mut complete).expect("credit checked actions");
    ensure_machine_transition_coverage(&schema, &complete).expect("checked successors count");
    for (transition, wrapper) in &wrappers {
        for counts in [None, Some(TlcCoverageCounts::default())] {
            let mut coverage = parse_tlc_coverage(&output);
            coverage.counts_by_operator.remove(wrapper);
            if let Some(counts) = counts {
                coverage.counts_by_operator.insert(wrapper.clone(), counts);
            }
            // A same-named imported operator or inner guard cannot mask a
            // missing/zero checked action in the companion.
            coverage.counts_by_operator.insert(
                transition.clone(),
                TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: 99,
                },
            );
            credit_machine_exclusivity_coverage(&schema, &mut coverage)
                .expect("credit checked actions");
            assert!(ensure_machine_transition_coverage(&schema, &coverage).is_err());
        }
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn companion_profiles_are_known_but_unknown_configs_still_fail() {
    let root = tempdir().expect("temporary root");
    let dir = root.path().join("specs/machines/grant_authority");
    fs::create_dir_all(&dir).expect("machine directory");
    for name in [
        "ci.cfg",
        "deep.cfg",
        "exclusivity-ci.cfg",
        "exclusivity-deep.cfg",
    ] {
        fs::write(dir.join(name), "").expect("known config");
    }
    assert!(
        collect_stale_cfg_mismatches(root.path())
            .expect("known profiles")
            .is_empty()
    );
    fs::write(dir.join("orphan.cfg"), "").expect("unknown config");
    let mismatches = collect_stale_cfg_mismatches(root.path()).expect("stale config detection");
    assert_eq!(mismatches.len(), 1);
    assert!(mismatches[0].ends_with("orphan.cfg"));
}

#[cfg(feature = "machine-authority")]
#[test]
fn canonical_machine_profile_requires_explicit_companion_opt_in() {
    assert_eq!(machine_profile_config(VerifyProfile::Ci, false), "ci.cfg");
    assert_eq!(
        machine_profile_config(VerifyProfile::Deep, false),
        "deep.cfg"
    );
    assert_eq!(
        machine_profile_config(VerifyProfile::Ci, true),
        "exclusivity-ci.cfg"
    );
    assert_eq!(
        machine_profile_config(VerifyProfile::Deep, true),
        "exclusivity-deep.cfg"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_census_rejects_missing_duplicate_unknown_and_stale_evidence() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_grant_authority_machine();
    let triggers = schema
        .transitions
        .iter()
        .map(exclusivity_trigger)
        .collect::<BTreeSet<_>>();
    let output = triggers.iter().fold(String::new(), |mut output, trigger| {
        writeln!(output, "\"MEERKAT_EXCLUSIVITY_DOMAIN {trigger} eligible\"")
            .expect("write to string");
        output
    });
    assert_eq!(
        exclusivity_domain_census(&schema, &[], &output).expect("complete evidence"),
        ExclusivityDomainCensus { total: 0, empty: 0 }
    );
    assert!(exclusivity_domain_census(&schema, &[], "").is_err());
    assert!(exclusivity_domain_census(&schema, &[], &format!("{output}{output}")).is_err());
    assert!(
        exclusivity_domain_census(
            &schema,
            &[],
            &format!("{output}MEERKAT_EXCLUSIVITY_DOMAIN input:typo eligible\n")
        )
        .is_err()
    );
    assert!(exclusivity_domain_census(&schema, &[], &output.replace("eligible", "maybe")).is_err());
    let stale =
        parse_exclusivity_baseline("GrantAuthorityMachine Ready input:Missing A B unproven-1811")
            .expect("baseline syntax");
    assert!(exclusivity_domain_census(&schema, &stale, &output).is_err());
    assert!(
        parse_exclusivity_baseline("GrantAuthorityMachine Ready input:Missing B A unproven-1811")
            .is_err()
    );
    assert!(parse_exclusivity_baseline("").is_err());
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_empty_domain_ratchet_refuses_increases_on_every_machine() {
    for schema in canonical_machine_schemas() {
        for profile in [VerifyProfile::Ci, VerifyProfile::Deep] {
            let ceiling = match (profile, schema.machine.as_str()) {
                (VerifyProfile::Ci, "MeerkatMachine") => 63,
                (VerifyProfile::Ci, "MobMachine") => 59,
                _ => 0,
            };
            let permitted = ExclusivityDomainCensus {
                total: ceiling + 1,
                empty: ceiling,
            };
            assert!(check_exclusivity_domain_ratchet(&schema, profile, &permitted).is_ok());
            let increased = ExclusivityDomainCensus {
                total: ceiling + 1,
                empty: ceiling + 1,
            };
            assert!(check_exclusivity_domain_ratchet(&schema, profile, &increased).is_err());
        }
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_census_counts_the_same_pair_when_its_payload_domain_changes() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_auth_machine();
    let pairs = parse_exclusivity_baseline("AuthMachine Expiring input:ObserveCredentialFreshness ObserveCredentialFreshnessExpiredFromExpiring ObserveCredentialFreshnessExpiring unproven-1811").expect("known unresolved pair");
    let output = schema
        .transitions
        .iter()
        .map(exclusivity_trigger)
        .collect::<BTreeSet<_>>()
        .iter()
        .fold(String::new(), |mut output, trigger| {
            writeln!(output, "\"MEERKAT_EXCLUSIVITY_DOMAIN {trigger} eligible\"")
                .expect("write to string");
            output
        });
    let eligible = exclusivity_domain_census(&schema, &pairs, &output).expect("nonempty domains");
    assert_eq!(eligible, ExclusivityDomainCensus { total: 1, empty: 0 });
    assert!(check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &eligible).is_ok());
    let output = output.replace(
        "input:ObserveCredentialFreshness eligible",
        "input:ObserveCredentialFreshness empty",
    );
    let empty =
        exclusivity_domain_census(&schema, &pairs, &output).expect("empty domain still reports");
    assert_eq!(empty, ExclusivityDomainCensus { total: 1, empty: 1 });
    assert!(check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &empty).is_err());
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_cli_is_opt_in_and_refuses_compositions() {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        verify: VerifyArgs,
    }
    let canonical = Cli::try_parse_from(["verify", "--all"]).expect("canonical selector");
    assert!(!canonical.verify.exclusivity);
    let companion =
        Cli::try_parse_from(["verify", "--all", "--exclusivity"]).expect("companion selector");
    assert!(companion.verify.exclusivity);
    assert!(
        Cli::try_parse_from([
            "verify",
            "--exclusivity",
            "--composition",
            "auth_lease_bundle"
        ])
        .is_err()
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_action_census_distinguishes_neither_one_and_both_firing() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_auth_machine();
    let pairs = parse_exclusivity_baseline("AuthMachine Expiring input:ObserveCredentialFreshness ObserveCredentialFreshnessExpiredFromExpiring ObserveCredentialFreshnessExpiring unproven-1811").expect("pair");
    let mut coverage = TlcCoverageSummary::default();
    let neither = exclusivity_action_census(&schema, &pairs, &coverage);
    assert_eq!(
        neither,
        ExclusivityActionCensus {
            total: 1,
            neither: 1,
            both: 0
        }
    );
    assert!(check_exclusivity_action_ratchet(&schema, VerifyProfile::Ci, &neither).is_err());
    coverage.counts_by_operator.insert(
        pairs[0].first.clone(),
        TlcCoverageCounts {
            truth_hits: 99,
            evaluations: 0,
        },
    );
    assert_eq!(
        exclusivity_action_census(&schema, &pairs, &coverage),
        neither,
        "guard evaluations alone do not count as successors"
    );
    coverage.counts_by_operator.insert(
        pairs[0].first.clone(),
        TlcCoverageCounts {
            truth_hits: 0,
            evaluations: 1,
        },
    );
    let one = exclusivity_action_census(&schema, &pairs, &coverage);
    assert_eq!(
        one,
        ExclusivityActionCensus {
            total: 1,
            neither: 0,
            both: 0
        }
    );
    assert!(check_exclusivity_action_ratchet(&schema, VerifyProfile::Ci, &one).is_ok());
    coverage.counts_by_operator.insert(
        pairs[0].second.clone(),
        TlcCoverageCounts {
            truth_hits: 0,
            evaluations: 1,
        },
    );
    assert_eq!(
        exclusivity_action_census(&schema, &pairs, &coverage),
        ExclusivityActionCensus {
            total: 1,
            neither: 0,
            both: 1
        }
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn workgraph_claim_profile_preserves_original_model_and_refuses_missing_anchors() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_work_graph_lifecycle_machine();
    let model = render_machine_semantic_model(&schema).expect("model");
    let companion = render_machine_exclusivity_model(&schema).expect("companion");
    let config = render_machine_exclusivity_cfg(&schema, false).expect("config");
    let (witness, witness_config) =
        workgraph_claim_profile(&model, &companion, &config).expect("claim profile");
    let body = companion.trim_end().rsplit_once('\n').expect("footer").0;
    assert!(
        witness.starts_with(body),
        "every generated guard/action is retained"
    );
    let restored = witness_config
        .replace("ExclusivityClaimWitnessOwnerValues", "WorkOwnerKeyValuesCi")
        .replace(
            "ExclusivityClaimWitnessStateConstraint",
            "CiStateConstraint",
        );
    assert_eq!(
        restored, config,
        "all original invariants/configuration survive"
    );
    assert!(witness.contains("CiStateConstraint /\\ model_step_count <= 2"));
    for anchor in [
        "  WorkOwnerKeyValues <- WorkOwnerKeyValuesCi\n",
        "  CiStateConstraint\n",
    ] {
        assert!(workgraph_claim_profile(&model, &companion, &config.replace(anchor, "")).is_err());
        assert!(workgraph_claim_profile(&model, &companion, &format!("{config}{anchor}")).is_err());
    }
    assert!(workgraph_claim_profile(&model, "no module footer", &config).is_err());
    assert!(
        workgraph_claim_profile(
            &format!("{model}\nExclusivityClaimWitnessOwnerValues == {{}}\n"),
            &companion,
            &config,
        )
        .is_err()
    );
    let census = ExclusivityActionCensus {
        total: 4,
        neither: 1,
        both: 0,
    };
    assert!(check_exclusivity_action_ratchet(&schema, VerifyProfile::Ci, &census).is_err());
}

/// The nightly Make target enables real TLC. Both negative controls complete
/// without invariant violations but must fail the action-coverage gate.
#[cfg(feature = "machine-authority")]
#[test]
fn workgraph_claim_witness_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = meerkat_machine_schema::catalog::dsl::dsl_work_graph_lifecycle_machine();
    let model = render_machine_semantic_model(&schema).expect("model");
    let companion = render_machine_exclusivity_model(&schema).expect("companion");
    let config = render_machine_exclusivity_cfg(&schema, false).expect("config");
    let dir = tempfile::tempdir().expect("claim controls directory");
    fs::write(dir.path().join("exclusivity.tla"), &companion).expect("companion");
    fs::write(dir.path().join("exclusivity-ci.cfg"), &config).expect("config");
    let budget = TlcRunBudget::resolve(Some(4), Some(900)).expect("budget");
    let empty_owners = model
        .lines()
        .map(|line| {
            if line.starts_with("WorkOwnerKeyValuesDeep == ") {
                "WorkOwnerKeyValuesDeep == {}"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert_ne!(empty_owners, model, "typed owner sample anchor must exist");
    let short_path = model.replace(
        "CiStateConstraint == /\\ model_step_count <= 5",
        "CiStateConstraint == /\\ model_step_count <= 1",
    );
    assert_ne!(short_path, model, "path-bound anchor must exist");
    for (name, input_model, missing) in [
        ("positive", &model, None),
        ("empty_owners", &empty_owners, Some("ClaimOpen")),
        (
            "unreachable_phase",
            &short_path,
            Some("ClassifyConfirmationAdmissionEvidenceKindInProgress"),
        ),
    ] {
        fs::write(dir.path().join("model.tla"), input_model).expect("model");
        let capture = run_workgraph_claim_witness(dir.path(), &schema, budget);
        assert!(
            capture
                .output
                .contains("Model checking completed. No error has been found."),
            "{name} must finish TLC: {}",
            capture.output
        );
        match missing {
            None => {
                capture.result.expect("all required checked actions fire");
            }
            Some(action) => {
                let error = capture.result.expect_err("green TLC alone is insufficient");
                assert!(
                    format!("{error:#}").contains(&format!(
                        "claim witness did not generate a checked successor for {action}"
                    )),
                    "{name}: {error:#}"
                );
            }
        }
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn mob_kickoff_exclusivity_requires_both_checked_successors() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let wrappers = machine_exclusivity_transition_names(&schema).expect("wrappers");
    let actions = ["KickoffMarkStarting", "KickoffMarkStartingReplayRunning"];
    for missing in actions {
        let mut coverage = TlcCoverageSummary::default();
        for action in actions {
            coverage.counts_by_operator.insert(
                wrappers[action].clone(),
                TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: u64::from(action != missing),
                },
            );
        }
        let error = ensure_mob_kickoff_exclusivity_coverage(&schema, &coverage)
            .expect_err("each arm required");
        assert!(format!("{error:#}").contains(missing));
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn work_declared_release_requires_both_checked_successors() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_work_declared_rows_lifecycle_machine();
    let wrappers = machine_exclusivity_transition_names(&schema).expect("wrappers");
    for missing in ["ReleaseOwed", "ReleaseRows"] {
        let mut coverage = TlcCoverageSummary::default();
        for action in ["ReleaseOwed", "ReleaseRows"] {
            coverage.counts_by_operator.insert(
                wrappers[action].clone(),
                TlcCoverageCounts {
                    truth_hits: 99,
                    evaluations: u64::from(action != missing),
                },
            );
        }
        let error = ensure_work_declared_release_coverage(&schema, &coverage)
            .expect_err("each arm required");
        assert!(format!("{error:#}").contains(missing));
    }
}

/// This handoff is registration-scoped. The registry sweep does not run its
/// companion. Require generated successors for every transition, including
/// the return paths that need an actual claimant.
#[cfg(feature = "machine-authority")]
#[test]
fn actor_materialization_tlc_controls() {
    let schema = meerkat_machine_schema::catalog::dsl::actor_materialization_production_schema();
    let artifacts = render_machine_verification_artifacts(&schema).expect("actor slot");
    let config = artifacts.exclusivity_ci_cfg;
    let empty = config.replace("ClaimIdValues <- ClaimIdValuesCi", "ClaimIdValues = {}");
    assert_ne!(config, empty, "the control must remove the claimants");
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let dir = tempfile::tempdir().expect("actor slot controls");
    fs::write(dir.path().join("model.tla"), artifacts.model).expect("model");
    fs::write(
        dir.path().join("exclusivity.tla"),
        artifacts.exclusivity_model,
    )
    .expect("companion");
    let budget = TlcRunBudget::resolve(Some(1), Some(120)).expect("budget");
    let check = |cfg: &str| {
        let name = "exclusivity-ci.cfg";
        fs::write(dir.path().join(name), cfg).expect("config");
        let mut coverage = run_tlc_capture(
            dir.path(),
            "actor-materialization",
            name,
            VerifyProfile::Ci,
            budget,
            true,
        )
        .result
        .expect("slot invariants and exclusivity must hold")
        .expect("coverage");
        credit_machine_exclusivity_coverage(&schema, &mut coverage).expect("checked actions");
        ensure_machine_transition_coverage(&schema, &coverage)
    };
    check(&config).expect("every slot transition must generate a successor");
    let error = check(&empty).expect_err("an empty claim domain must lose coverage");
    assert!(error.to_string().contains("BeginPrepared"), "{error:#}");
}

#[cfg(feature = "machine-authority")]
#[test]
fn work_declared_release_tlc_controls() {
    use meerkat_machine_schema::Expr;

    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = meerkat_machine_schema::catalog::dsl::dsl_work_declared_rows_lifecycle_machine();
    let companion = render_machine_exclusivity_model(&schema).expect("companion");
    let model = render_machine_semantic_model(&schema).expect("model");
    let config = render_machine_exclusivity_cfg(&schema, false).expect("config");
    let budget = TlcRunBudget::resolve(Some(4), Some(120)).expect("budget");
    for missing in [None, Some("ReleaseOwed"), Some("ReleaseRows")] {
        let dir = tempfile::tempdir().expect("declared-rows control");
        let mut changed = companion.clone();
        if let Some(action) = missing {
            let needle = format!("Checked_{action}(");
            let selected = |line: &&str| line.starts_with("    \\/ ") && line.contains(&needle);
            assert_eq!(companion.lines().filter(selected).count(), 1);
            changed = companion
                .lines()
                .filter(|line| !selected(line))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            assert_ne!(changed, companion);
        }
        fs::write(dir.path().join("model.tla"), &model).expect("model");
        fs::write(dir.path().join("exclusivity.tla"), changed).expect("companion");
        fs::write(dir.path().join("exclusivity-ci.cfg"), &config).expect("config");
        let checked = run_tlc_capture(
            dir.path(),
            "declared-rows-release-control",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            budget,
            true,
        );
        let coverage = checked
            .result
            .expect("invariants must pass even with a path removed")
            .expect("counters");
        let required = ensure_work_declared_release_coverage(&schema, &coverage);
        if let Some(action) = missing {
            assert!(
                format!("{:#}", required.expect_err("missing action must fail")).contains(action)
            );
        } else {
            required.expect("both actions generate successors");
        }
        eprintln!("declared-rows real TLC control missing={missing:?}: expected coverage verdict");
    }
    let mut mutant = schema;
    let helper = mutant
        .helpers
        .iter_mut()
        .find(|h| h.name == "released_with_mob")
        .expect("release helper");
    let Expr::And(guards) = &mut helper.body else {
        panic!("release conjunction")
    };
    assert_eq!(guards.len(), 2);
    let removed = guards.remove(1);
    assert!(matches!(removed, Expr::Or(_)));
    assert!(format!("{removed:?}").contains("Binding(\"mob_now\")"));
    let changed_model = render_machine_semantic_model(&mutant).expect("mutant model");
    let changed_companion = render_machine_exclusivity_model(&mutant).expect("mutant companion");
    assert_ne!(changed_model, model);
    let dir = tempfile::tempdir().expect("overlap control");
    fs::write(dir.path().join("model.tla"), changed_model).expect("model");
    fs::write(dir.path().join("exclusivity.tla"), changed_companion).expect("companion");
    fs::write(dir.path().join("exclusivity-ci.cfg"), config).expect("config");
    let checked = run_tlc_capture(
        dir.path(),
        "declared-rows-release-overlap",
        "exclusivity-ci.cfg",
        VerifyProfile::Ci,
        budget,
        true,
    );
    assert!(checked.result.is_err());
    assert!(
        checked
            .output
            .contains("Invariant NoAmbiguousTransition is violated"),
        "{}",
        checked.output
    );
    eprintln!("declared-rows missing standing condition: NoAmbiguousTransition violated");
}

/// Removing the identity sample must fail the domain and named-action gates.
/// After the retirement helper proofs, removing the runtime-id sample leaves
/// the unresolved census unchanged: kickoff uses identity alone. Both mutations
/// still complete real TLC searches. This isolates the ordinary CI profile; the
/// complete Mob sweep applies its tighter aggregate ratchet after supplements.
#[cfg(feature = "machine-authority")]
#[test]
fn mob_kickoff_exclusivity_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = meerkat_machine_schema::catalog::dsl::dsl_mob_machine();
    let baseline = read_exclusivity_baseline(&repo_root().expect("root")).expect("baseline");
    let dir = tempfile::tempdir().expect("Mob controls directory");
    fs::write(
        dir.path().join("model.tla"),
        render_machine_semantic_model(&schema).expect("model"),
    )
    .expect("model");
    fs::write(
        dir.path().join("exclusivity.tla"),
        render_machine_exclusivity_model(&schema).expect("companion"),
    )
    .expect("companion");
    let config = render_machine_exclusivity_cfg(&schema, false).expect("config");
    let budget = TlcRunBudget::resolve(Some(4), Some(180)).expect("budget");
    for missing in [
        None,
        Some("AgentIdentityValues"),
        Some("AgentRuntimeIdValues"),
    ] {
        let mut input = config.clone();
        if let Some(domain) = missing {
            let line = config
                .lines()
                .find(|line| line.starts_with(&format!("  {domain} = ")))
                .expect("sample");
            input = input.replace(line, &format!("  {domain} = {{}}"));
            assert_ne!(input, config);
        }
        fs::write(dir.path().join("exclusivity-ci.cfg"), input).expect("config");
        let capture = run_tlc_capture(
            dir.path(),
            "mob-kickoff-control",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            budget,
            true,
        );
        let mut coverage = capture
            .result
            .expect("TLC must complete without invariant violations")
            .expect("counters");
        let actions = ensure_mob_kickoff_exclusivity_coverage(&schema, &coverage);
        let domains =
            exclusivity_domain_census(&schema, &baseline, &capture.output).expect("domain census");
        credit_machine_exclusivity_coverage(&schema, &mut coverage).expect("checked coverage");
        let census = exclusivity_action_census(&schema, &baseline, &coverage);
        eprintln!("Mob sample control missing={missing:?}: {domains:?}; {census:?}");
        assert_eq!(domains.total, 60);
        if missing == Some("AgentIdentityValues") {
            assert!(
                check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &domains).is_err(),
                "missing {missing:?}: {domains:?}"
            );
            let error = actions.expect_err("green TLC alone is insufficient");
            assert!(
                format!("{error:#}").contains("Mob kickoff did not generate a checked successor")
            );
            assert_eq!(domains.empty, 60);
            assert_eq!(census.both, 0);
            assert_eq!(
                census.neither, 60,
                "missing identity loses the kickoff pair"
            );
        } else {
            actions.expect("both kickoff actions generate successors");
            assert_eq!(domains.empty, 59);
            assert_eq!(census.both, 1);
            check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &domains)
                .expect("domain gate");
            assert_eq!(
                census.neither, 59,
                "ordinary CI profile, without supplements"
            );
        }
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn meerkat_rotation_profile_preserves_guards_and_rejects_drift() {
    // Coverage helpers inspect the shared transition source; emitted model
    // bytes come from the explicitly typed canonical projection.
    let typed = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let rendered = meerkat_machine_codegen::render_typed_machine_artifacts(&typed)
        .expect("typed canonical artifacts");
    let projection = typed_projections::TypedCoverage::from_rendered(&typed, &rendered)
        .expect("same typed render supplies coverage names");
    let model = rendered.verification.model;
    let companion = rendered.verification.exclusivity_model;
    let config = rendered.verification.exclusivity_ci_cfg;
    let (witness, witness_config) =
        meerkat_rotation_profile(&projection, &model, &companion, &config).expect("profile");
    let (original_prefix, original_next) = companion
        .split_once("\nExclusivityNext ==\n")
        .expect("Next");
    let (witness_prefix, witness_next) =
        witness.split_once("\nExclusivityNext ==\n").expect("Next");
    assert_eq!(
        original_prefix, witness_prefix,
        "all sibling guards, Init and checked bodies survive unchanged"
    );
    let suffix = original_next.split_once("\n\n").expect("Next end").1;
    let original_tail = suffix.trim_end().rsplit_once('\n').expect("footer").0;
    assert!(
        witness_next
            .split_once("\n\n")
            .expect("Next end")
            .1
            .starts_with(original_tail)
    );
    let restored = witness_config
        .replace("StringValues = {\"sessionid_1\"}", "StringValues = {}")
        .replace(
            "SessionIdValues = {\"sessionid_1\"}",
            "SessionIdValues = {}",
        )
        .replace("RunIdValues = {\"runid_1\"}", "RunIdValues = {}")
        .replace(
            "ExclusivityRotationWitnessStateConstraint",
            "CiStateConstraint",
        );
    assert_eq!(
        restored, config,
        "original invariants and all other config survive"
    );
    assert!(witness.contains("DeepStateConstraint /\\ model_step_count <= 6"));
    let deep = rendered.verification.exclusivity_deep_cfg;
    for (domain, sample) in [
        ("StringValues", "sessionid_1"),
        ("SessionIdValues", "sessionid_1"),
        ("RunIdValues", "runid_1"),
    ] {
        assert!(
            deep.lines()
                .find(|line| line.starts_with(&format!("  {domain} = ")))
                .expect("Deep domain")
                .contains(&format!("\"{sample}\"")),
            "sample belongs to the generated Deep domain"
        );
    }
    assert_eq!(meerkat_rotation_witness_actions().len(), 102);
    let next = witness_next.split_once("\n\n").expect("Next end").0;
    assert_eq!(
        next.lines().count(),
        meerkat_rotation_witness_actions().len() + 1
    );
    for line in next.lines() {
        assert!(
            original_next.lines().any(|original| original == line),
            "never rewrite a selected disjunct"
        );
    }
    for anchor in [
        "  StringValues = {}\n",
        "  SessionIdValues = {}\n",
        "  RunIdValues = {}\n",
        "  CiStateConstraint\n",
    ] {
        assert!(
            meerkat_rotation_profile(&projection, &model, &companion, &config.replace(anchor, ""))
                .is_err()
        );
        assert!(
            meerkat_rotation_profile(
                &projection,
                &model,
                &companion,
                &format!("{config}{anchor}")
            )
            .is_err()
        );
    }
    assert!(
        meerkat_rotation_profile(
            &projection,
            &model,
            &format!("{companion}\nExclusivityRotationWitnessStateConstraint == TRUE\n"),
            &config
        )
        .is_err()
    );
    let wrappers = machine_exclusivity_transition_names(&projection).expect("wrappers");
    let selected = meerkat_rotation_witness_actions()
        .iter()
        .map(|action| wrappers[action].clone())
        .collect();
    for invalid in [
        companion.replace("\nExclusivityNext ==\n", "\nWrongNext ==\n"),
        companion.replace("    \\/ Checked_Initialize\n", ""),
        companion.replace(
            "    \\/ Checked_Initialize\n",
            "    \\/ Checked_Initialize\n    \\/ Checked_Initialize\n",
        ),
        companion.replace("    \\/ ExclusivityTerminalStutter", "    \\/ OtherStutter"),
    ] {
        assert!(project_exclusivity_next(&invalid, &selected).is_err());
    }
    for missing in &[
        "Initialize",
        "SupervisorRotationNextPublishedDestroyed",
        "SupervisorTrustEdgePublishedStopped",
    ] {
        let coverage = TlcCoverageSummary {
            counts_by_operator: meerkat_rotation_witness_actions()
                .iter()
                .map(|action| {
                    (
                        wrappers[action].clone(),
                        TlcCoverageCounts {
                            truth_hits: 99,
                            evaluations: u64::from(action.as_str() != *missing),
                        },
                    )
                })
                .collect(),
        };
        let error = ensure_meerkat_rotation_witness_coverage(&projection, &coverage)
            .expect_err("every named successor required");
        assert!(format!("{error:#}").contains(missing));
    }
}

/// Actual TLC controls: missing payload domains and a too-short path are green models
/// but fail successor requirements. An ambiguous sibling excluded from Next
/// must still violate NoAmbiguousTransition through a selected action.
#[cfg(feature = "machine-authority")]
#[test]
fn meerkat_rotation_witness_tlc_controls() {
    if std::env::var("MEERKAT_EXCLUSIVITY_TLC").as_deref() != Ok("1") {
        return;
    }
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let baseline = read_exclusivity_baseline(&repo_root().expect("root")).expect("baseline");
    // Coverage helpers inspect the shared transition source; emitted model
    // bytes come from the explicitly typed canonical projection.
    let typed = meerkat_machine_schema::catalog::dsl::dsl_typed_meerkat_machine();
    let rendered = meerkat_machine_codegen::render_typed_machine_artifacts(&typed)
        .expect("typed canonical artifacts");
    let projection = typed_projections::TypedCoverage::from_rendered(&typed, &rendered)
        .expect("same typed render supplies coverage names");
    let model = rendered.verification.model;
    let companion = rendered.verification.exclusivity_model;
    let config = rendered.verification.exclusivity_ci_cfg;
    let dir = tempfile::tempdir().expect("rotation controls");
    fs::write(dir.path().join("model.tla"), &model).expect("model");
    fs::write(dir.path().join("exclusivity.tla"), &companion).expect("companion");
    fs::write(dir.path().join("exclusivity-ci.cfg"), &config).expect("config");
    let budget = TlcRunBudget::resolve(Some(4), Some(180)).expect("budget");
    let positive = run_meerkat_rotation_witness(
        dir.path(),
        &projection,
        TlcRunBudget {
            cap: MEERKAT_ROTATION_WITNESS_CAP,
            ..budget
        },
    );
    assert!(
        positive.result.is_ok(),
        "{}\n{:?}",
        positive.output,
        positive.result
    );
    let mut coverage = positive
        .result
        .expect("production witness succeeds")
        .expect("counters");
    credit_machine_exclusivity_coverage(&projection, &mut coverage).expect("checked coverage");
    let census = exclusivity_action_census(&schema, &baseline, &coverage);
    // Pin this witness's coverage, not the unrelated baseline pairs that
    // shrink as other guards are proved exclusive. Report those below.
    // Twelve of the rotation's own pairs left the baseline (and this count)
    // when the submission's Unavailable arm stopped overlapping the two
    // terminal Existing arms.
    assert_eq!(census.both, 60);
    eprintln!("Meerkat rotation positive: {census:?}");

    let (witness, witness_config) =
        meerkat_rotation_profile(&projection, &model, &companion, &config).expect("profile");
    fs::write(dir.path().join("exclusivity-ci.cfg"), &witness_config).expect("config");
    for (name, mutated, mutated_config, control_budget) in [
        (
            "empty_strings",
            witness.clone(),
            // Starving every scheduled Idle action is also a deadlock. Disable
            // only that check in this negative control, so invariant success
            // must still be rejected by the independent successor gate.
            format!(
                "{}\nCHECK_DEADLOCK FALSE\n",
                witness_config.replace("StringValues = {\"sessionid_1\"}", "StringValues = {}")
            ),
            budget,
        ),
        (
            "empty_session_ids",
            witness.clone(),
            witness_config.replace(
                "SessionIdValues = {\"sessionid_1\"}",
                "SessionIdValues = {}",
            ),
            budget,
        ),
        (
            "empty_run_ids",
            witness.clone(),
            witness_config.replace("RunIdValues = {\"runid_1\"}", "RunIdValues = {}"),
            // Emptying RunIdValues still left 1,289 states queued at the
            // last progress report before the 180s timeout (job 160990396217).
            // TLC must finish before we can check for missing successors.
            TlcRunBudget {
                cap: Duration::from_mins(5),
                ..budget
            },
        ),
        (
            "short_path",
            witness.replace(
                "DeepStateConstraint /\\ model_step_count <= 6",
                "DeepStateConstraint /\\ model_step_count <= 4",
            ),
            witness_config.clone(),
            budget,
        ),
    ] {
        assert!(mutated != witness || mutated_config != witness_config);
        fs::write(dir.path().join("exclusivity.tla"), mutated).expect("mutant");
        fs::write(dir.path().join("exclusivity-ci.cfg"), mutated_config).expect("mutant config");
        let capture = run_tlc_capture(
            dir.path(),
            name,
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            control_budget,
            true,
        );
        assert!(
            capture.result.is_ok(),
            "{name}: {}\n{:?}",
            capture.output,
            capture.result
        );
        let coverage = capture
            .result
            .expect("negative must complete TLC without invariant violations")
            .expect("counters");
        let error = ensure_meerkat_rotation_witness_coverage(&projection, &coverage)
            .expect_err("green TLC alone is insufficient");
        assert!(format!("{error:#}").contains("did not generate a checked successor"));
        eprintln!("Meerkat rotation {name}: rejected missing successors: {error:#}");
    }
    let wrappers = machine_exclusivity_transition_names(&projection).expect("wrappers");
    let selected = meerkat_rotation_witness_actions()
        .iter()
        .filter(|action| action.as_str() != "SubmitSupervisorRotationConflictRunning")
        .map(|action| wrappers[action].clone())
        .collect();
    let projected = project_exclusivity_next(&witness, &selected)
        .expect("omit conflicting action from scheduling");
    let header = "GuardEnabled_SubmitSupervisorRotationConflictRunning(";
    let start = projected.find(header).expect("retained sibling guard");
    let end = start + projected[start..].find("\n\n").expect("guard end");
    let declaration_end = start + projected[start..].find(" ==\n").expect("guard body") + 4;
    let mut ambiguous = projected;
    ambiguous.replace_range(declaration_end..end, "    TRUE");
    fs::write(dir.path().join("exclusivity.tla"), ambiguous).expect("ambiguity mutant");
    fs::write(dir.path().join("exclusivity-ci.cfg"), &witness_config).expect("config");
    let capture = run_tlc_capture(
        dir.path(),
        "excluded_ambiguous_sibling",
        "exclusivity-ci.cfg",
        VerifyProfile::Ci,
        budget,
        true,
    );
    assert!(
        capture.result.is_err(),
        "excluded sibling must still be checked"
    );
    assert!(
        capture
            .output
            .contains("Invariant NoAmbiguousTransition is violated"),
        "{}",
        capture.output
    );
    eprintln!(
        "Meerkat rotation excluded ambiguous sibling: NoAmbiguousTransition violated as required"
    );
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_action_ratchet_checks_each_machine_boundary() {
    for schema in canonical_machine_schemas() {
        for profile in [VerifyProfile::Ci, VerifyProfile::Deep] {
            let ceiling = match (profile, schema.machine.as_str()) {
                (VerifyProfile::Deep, "MeerkatMachine") => 12,
                (_, "MobMachine") => 2,
                _ => 0,
            };
            let at_limit = ExclusivityActionCensus {
                total: ceiling,
                both: 0,
                neither: ceiling,
            };
            assert!(check_exclusivity_action_ratchet(&schema, profile, &at_limit).is_ok());
            let above = ExclusivityActionCensus {
                total: ceiling + 1,
                both: 0,
                neither: ceiling + 1,
            };
            assert!(check_exclusivity_action_ratchet(&schema, profile, &above).is_err());
        }
    }
}

#[cfg(feature = "machine-authority")]
#[test]
fn exclusivity_ci_ratchets_reject_lost_successors_and_new_empty_domains() {
    let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
    let baseline = read_exclusivity_baseline(&repo_root().expect("repository root"))
        .expect("current structural baseline");
    let pairs = baseline
        .iter()
        .filter(|pair| pair.machine == schema.machine.as_str())
        .collect::<Vec<_>>();
    // Synthetic census controls mirror the measured Ci pair pattern. They
    // exercise rejection of lost evidence, not TLC reachability themselves.
    let mut coverage = TlcCoverageSummary::default();
    for pair in &pairs {
        for name in [&pair.first, &pair.second] {
            coverage.counts_by_operator.insert(
                name.clone(),
                TlcCoverageCounts {
                    truth_hits: 0,
                    evaluations: 1,
                },
            );
        }
    }
    let measured_pattern = exclusivity_action_census(&schema, &baseline, &coverage);
    assert_eq!(
        measured_pattern,
        ExclusivityActionCensus {
            total: 63,
            both: 63,
            neither: 0,
        }
    );
    assert!(
        check_exclusivity_action_ratchet(&schema, VerifyProfile::Ci, &measured_pattern).is_ok()
    );
    for name in [
        "ObserveSupervisorRotationCompletedAttached",
        "ObserveSupervisorRotationNotFoundAttached",
    ] {
        let counts = coverage
            .counts_by_operator
            .get_mut(name)
            .expect("covered checked action");
        counts.evaluations = 0;
        counts.truth_hits = 1_000;
    }
    let lost_successors = exclusivity_action_census(&schema, &baseline, &coverage);
    assert_eq!(lost_successors.neither, 1);
    assert!(
        check_exclusivity_action_ratchet(&schema, VerifyProfile::Ci, &lost_successors).is_err()
    );
    assert!(
        check_exclusivity_action_ratchet(&schema, VerifyProfile::Deep, &lost_successors).is_ok()
    );

    let empty_triggers = pairs
        .iter()
        .map(|pair| pair.trigger.as_str())
        .collect::<BTreeSet<_>>();
    let output = schema
        .transitions
        .iter()
        .map(exclusivity_trigger)
        .collect::<BTreeSet<_>>()
        .iter()
        .fold(String::new(), |mut output, trigger| {
            let status = if empty_triggers.contains(trigger.as_str()) {
                "empty"
            } else {
                "eligible"
            };
            writeln!(output, "MEERKAT_EXCLUSIVITY_DOMAIN {trigger} {status}")
                .expect("write to string");
            output
        });
    let domains = exclusivity_domain_census(&schema, &baseline, &output)
        .expect("complete synthetic domain evidence");
    assert_eq!(
        domains,
        ExclusivityDomainCensus {
            total: 63,
            empty: 63
        }
    );
    assert!(check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &domains).is_ok());
    // Every remaining Meerkat pair already has an empty Ci domain. Add
    // one former, eligible pair to the fixture to test the 63 -> 64 boundary.
    let mut extended = baseline.clone();
    extended.push(ExclusivityPair {
        machine: schema.machine.as_str().into(),
        phase: "Idle".into(),
        trigger: "input:AdmitModelRoutingAssistantTurn".into(),
        first: "AdmitPendingFiniteSwitchTurnIdle".into(),
        second: "DecrementFiniteSwitchTurnIdle".into(),
    });
    let eligible = exclusivity_domain_census(&schema, &extended, &output)
        .expect("one eligible pair added to fixture");
    assert_eq!(
        eligible,
        ExclusivityDomainCensus {
            total: 64,
            empty: 63
        }
    );
    assert!(check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &eligible).is_ok());
    let lost_domain = output.replace(
        "input:AdmitModelRoutingAssistantTurn eligible",
        "input:AdmitModelRoutingAssistantTurn empty",
    );
    let domains = exclusivity_domain_census(&schema, &extended, &lost_domain)
        .expect("empty domain still reports");
    assert_eq!(
        domains,
        ExclusivityDomainCensus {
            total: 64,
            empty: 64
        }
    );
    assert!(check_exclusivity_domain_ratchet(&schema, VerifyProfile::Ci, &domains).is_err());
}
