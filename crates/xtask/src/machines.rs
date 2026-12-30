use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{BufRead, BufReader, Write as _},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, ValueEnum};
use meerkat_machine_codegen::{
    composition_route_coverage_operator_name, composition_scheduler_coverage_operator_name,
    composition_witness_cfg_name, merge_mapping_document, render_composition_contract_markdown,
    render_composition_mapping_coverage, render_generated_kernel_mod_with_typed,
    render_machine_contract_markdown, render_machine_kernel_module,
    render_machine_mapping_coverage, render_typed_composition_artifacts,
    render_typed_machine_artifacts,
};
#[cfg(test)]
use meerkat_machine_codegen::{
    render_machine_exclusivity_cfg, render_machine_exclusivity_model,
    render_machine_semantic_model, render_machine_verification_artifacts,
};
use meerkat_machine_schema::{
    CompositionCoverageManifest, CompositionSchema, CompositionWitness, CoverageValidationMode,
    MachineCoverageManifest, MachineProductionOwnerRelation, MachineSchema, TriggerKind,
    TypedMachineCatalog, TypedMachineSchema, canonical_composition_coverage_manifests,
    canonical_composition_schemas, canonical_machine_coverage_manifests,
    canonical_machine_production_owner_relations, canonical_machine_schemas,
    canonical_typed_machine_catalog, validate_composition_anchor_target, validate_coverage_catalog,
    validate_machine_anchor_target,
};
use quote::ToTokens;
use serde::Serialize;

pub use crate::authority_language::collect_authority_language_mismatches;
use syn::spanned::Spanned;
use syn::visit::Visit;

#[cfg(test)]
mod guard_dead_binding_controls;
#[cfg(test)]
mod guard_permutation_controls;
mod guard_prefix_artifacts;
mod typed_projections;
use typed_projections::ExclusivityProjection;
#[cfg(test)]
mod guard_prefix_controls;

mod detached_delivery;
mod exclusivity_groups;
#[cfg(test)]
mod finite_switch;
mod image_admission;
mod image_terminal;
mod live_context_deferral;
mod live_token;
#[cfg(test)]
mod mob_binding_helpers;
#[cfg(test)]
mod mob_generation_recovery;
mod mob_member_removal;
mod mob_placed_completion_custody;
mod mob_placed_kickoff_custody;
mod mob_remote_turn_custody;
mod recovery_cancellation;
#[cfg(test)]
mod rotation_receipt_boundary;
mod routing_handoff;
mod run_start_release;
mod submit_rejection;

#[derive(Debug, Clone, Args)]
pub struct SelectionArgs {
    /// Operate on every registered machine and composition.
    #[arg(long)]
    pub all: bool,
    /// Restrict work to one or more machine names or machine slugs.
    #[arg(long = "machine")]
    pub machines: Vec<String>,
    /// Restrict work to one or more composition names.
    #[arg(long = "composition")]
    pub compositions: Vec<String>,
}

#[derive(Debug, Clone, Args)]
pub struct VerifyArgs {
    #[command(flatten)]
    selection: SelectionArgs,
    /// Validate the canonical registry only and skip TLC execution.
    #[arg(long)]
    skip_tlc: bool,
    /// Skip the full ci.cfg/deep.cfg TLC sweep for selected broad compositions
    /// after drift validation. Their scripted witnesses still run.
    #[arg(long = "skip-tlc-composition")]
    skip_tlc_compositions: Vec<String>,
    /// Skip Cargo-backed kernel/owner tests after drift and TLC checks.
    ///
    /// Bazel remote tests run from runfiles, not from a Git checkout, so the
    /// Cargo-backed post-checks are covered by Bazel test targets instead.
    #[arg(long)]
    skip_cargo_tests: bool,
    /// Run standalone transition-exclusivity companions instead of the canonical models.
    /// With --all this selects machines only; compositions have no companion.
    #[arg(long, conflicts_with = "compositions")]
    exclusivity: bool,
    /// Run one complete, disjoint nightly companion group from nightly.yml.
    #[arg(long, requires = "exclusivity", conflicts_with_all = ["all", "machines", "compositions"])]
    exclusivity_group: Option<String>,
    /// TLC config profile to run.
    #[arg(long, value_enum, default_value_t = VerifyProfile::Ci)]
    profile: VerifyProfile,
    /// TLC worker count. Defaults to local core count or TLC_WORKERS.
    #[arg(long)]
    workers: Option<usize>,
    /// Wall-clock cap for each TLC run, in seconds. A run that hits it is
    /// killed and fails as INCOMPLETE. Defaults to TLC_RUN_CAP_SECS or 900.
    #[arg(long)]
    tlc_run_cap_secs: Option<u64>,
}

#[derive(Debug, Clone, Args)]
pub struct HopcroftArgs {
    #[command(flatten)]
    selection: SelectionArgs,
    /// TLC config profile to dump.
    #[arg(long, value_enum, default_value_t = VerifyProfile::Ci)]
    profile: VerifyProfile,
    /// TLC worker count. Defaults to local core count or TLC_WORKERS.
    #[arg(long)]
    workers: Option<usize>,
    /// Seed the initial quotient partition with a state observation signature.
    #[arg(long, value_enum, default_value_t = HopcroftObservation::None)]
    observation: HopcroftObservation,
    /// Persist DOT dumps, TLC logs, and JSON summaries under this directory.
    #[arg(long)]
    artifact_dir: Option<PathBuf>,
    /// Emit the full audit map: field-ablation summaries plus mixed-phase pair audits.
    #[arg(long)]
    audit_map: bool,
    /// Reuse an existing `graph.dot` under `--artifact-dir` instead of rerunning TLC.
    #[arg(long)]
    reuse_existing_dump: bool,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum VerifyProfile {
    Ci,
    Deep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HopcroftObservation {
    /// Pure behavior quotient seeded with a single initial partition.
    None,
    /// Preserve the `phase` snapshot as part of the observation signature.
    Phase,
    /// Preserve the full snapshot (minus `model_step_count`) as the observation signature.
    Full,
}

pub fn machine_codegen(args: SelectionArgs) -> Result<()> {
    let registry = CanonicalRegistry::load();
    registry.validate()?;

    let selection = registry.select(&args)?;
    let root = repo_root()?;
    println!(
        "machine-codegen: {} machine(s), {} composition(s)",
        selection.machines.len(),
        selection.compositions.len()
    );
    machine_codegen_at_root(&root, &selection)
}

pub fn machine_verify(args: VerifyArgs) -> Result<()> {
    let registry = CanonicalRegistry::load();
    registry.validate()?;

    let root = repo_root()?;
    let group_selection;
    let selection_args = if let Some(group) = &args.exclusivity_group {
        if !matches!(args.profile, VerifyProfile::Ci) {
            bail!("nightly exclusivity groups require the CI profile");
        }
        group_selection = SelectionArgs {
            all: false,
            machines: exclusivity_groups::select_group(&root, &registry, group)?,
            compositions: Vec::new(),
        };
        &group_selection
    } else {
        &args.selection
    };
    let mut selection = registry.select(selection_args)?;
    if args.exclusivity {
        selection.compositions.clear();
    }
    let budget = TlcRunBudget::resolve(args.workers, args.tlc_run_cap_secs)?;
    let skip_tlc_compositions =
        resolve_skip_tlc_compositions(&selection, &args.skip_tlc_compositions)?;
    println!(
        "machine-verify ({:?}): {} machine(s), {} composition(s), tlc={}, per-run cap {}s",
        args.profile,
        selection.machines.len(),
        selection.compositions.len(),
        !args.skip_tlc,
        budget.cap.as_secs()
    );
    machine_verify_at_root(&root, &selection, &args, budget, &skip_tlc_compositions)
}

pub fn machine_hopcroft(args: HopcroftArgs) -> Result<()> {
    let registry = CanonicalRegistry::load();
    registry.validate()?;

    let selection = registry.select(&args.selection)?;
    let root = repo_root()?;
    ensure_no_drift(&root, &selection)?;

    if !args.reuse_existing_dump && which::which("tlc").is_err() {
        bail!("tlc not on PATH; machine-hopcroft requires the TLC CLI");
    }

    let workers = resolve_tlc_workers(args.workers)?;
    println!(
        "machine-hopcroft ({:?}, {:?}): {} machine(s), {} composition(s)",
        args.profile,
        args.observation,
        selection.machines.len(),
        selection.compositions.len()
    );

    let artifact_dir = args
        .artifact_dir
        .as_deref()
        .map(|path| {
            let resolved = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };
            fs::create_dir_all(&resolved)
                .with_context(|| format!("create artifact dir {}", resolved.display()))?;
            Ok::<PathBuf, anyhow::Error>(resolved)
        })
        .transpose()?;

    let mut items = Vec::new();
    for machine in &selection.machines {
        let dir = machine_dir(&root, &machine.slug);
        let artifact_subdir = artifact_dir.as_deref().map(|base| base.join(&machine.slug));
        items.push(run_hopcroft_for_target(
            &root,
            HopcroftTarget {
                kind: "machine",
                display_name: machine.schema.machine.as_str(),
                slug: &machine.slug,
                dir: &dir,
                machine_schema: Some(&machine.schema),
            },
            args.profile,
            workers,
            args.observation,
            args.audit_map,
            args.reuse_existing_dump,
            artifact_subdir.as_deref(),
        )?);
    }

    for composition in &selection.compositions {
        let dir = composition_dir(&root, &composition.slug);
        let artifact_subdir = artifact_dir
            .as_deref()
            .map(|base| base.join(&composition.slug));
        items.push(run_hopcroft_for_target(
            &root,
            HopcroftTarget {
                kind: "composition",
                display_name: composition.schema.name.as_str(),
                slug: &composition.slug,
                dir: &dir,
                machine_schema: None,
            },
            args.profile,
            workers,
            args.observation,
            args.audit_map,
            args.reuse_existing_dump,
            artifact_subdir.as_deref(),
        )?);
    }

    if let Some(artifact_dir) = artifact_dir {
        let summary_path = artifact_dir.join("summary.json");
        let root_summary = HopcroftRunSummary {
            observation: args.observation,
            profile: verify_profile_name(args.profile).into(),
            items,
        };
        fs::write(
            &summary_path,
            serde_json::to_vec_pretty(&root_summary).context("serialize hopcroft summary")?,
        )
        .with_context(|| format!("write {}", summary_path.display()))?;
        println!("wrote {}", summary_path.display());
    }

    Ok(())
}

pub fn machine_check_drift(args: SelectionArgs) -> Result<()> {
    let registry = CanonicalRegistry::load();
    registry.validate()?;

    let selection = registry.select(&args)?;
    let root = repo_root()?;
    println!(
        "machine-check-drift: checking {} machine(s), {} composition(s)",
        selection.machines.len(),
        selection.compositions.len()
    );
    let mut mismatches = collect_drift_mismatches(&root, &selection)?;
    mismatches.extend(collect_coverage_anchor_mismatches(&root, &selection));
    mismatches.extend(collect_machine_inventory_mismatches(&root)?);
    mismatches.extend(collect_production_machine_owner_relation_mismatches(&root)?);
    mismatches.extend(collect_generated_kernel_boundary_mismatches(&root)?);
    mismatches.extend(collect_authority_language_mismatches(&root)?);
    mismatches.extend(collect_stale_cfg_mismatches(&root)?);
    mismatches.extend(collect_peer_response_terminal_projection_mismatches(&root)?);
    mismatches.extend(collect_direct_flow_reducer_transition_mismatches(&root)?);
    mismatches.extend(collect_mob_runtime_catalog_command_gate_mismatches(&root)?);

    if !mismatches.is_empty() {
        bail!(
            "machine authority drift detected:\n{}",
            mismatches
                .into_iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    println!("machine authority artifacts are up to date");
    Ok(())
}

pub fn machine_codegen_at_root(root: &Path, selection: &Selection) -> Result<()> {
    let registry = CanonicalRegistry::load();
    prune_stale_generated_kernel_modules(root, &registry)?;
    write_generated(
        &generated_kernel_mod_path(root),
        &render_generated_kernel_mod_with_typed(&registry.machines),
    )?;

    for machine in &selection.machines {
        remove_legacy_authority_path(&machine_authority_path(root, &machine.slug))?;
        let typed = machine.typed_projection()?;
        let rendered = render_typed_machine_artifacts(typed)
            .with_context(|| format!("render typed machine artifacts for `{}`", machine.slug))?;
        let artifacts = &rendered.verification;
        write_generated(&machine_model_path(root, &machine.slug), &artifacts.model)?;
        write_generated(&machine_ci_path(root, &machine.slug), &rendered.ci_cfg)?;
        write_generated(&machine_deep_path(root, &machine.slug), &rendered.deep_cfg)?;
        let dir = machine_dir(root, &machine.slug);
        write_generated(&dir.join("exclusivity.tla"), &artifacts.exclusivity_model)?;
        write_generated(
            &dir.join(guard_prefix_artifacts::MANIFEST_NAME),
            &guard_prefix_artifacts::render_typed_manifest(typed, artifacts)?,
        )?;
        for (config, name) in [
            (&artifacts.exclusivity_ci_cfg, "exclusivity-ci.cfg"),
            (&artifacts.exclusivity_deep_cfg, "exclusivity-deep.cfg"),
        ] {
            write_generated(&dir.join(name), config)?;
        }
        write_generated(
            &machine_contract_path(root, &machine.slug),
            &render_machine_contract_markdown(&machine.schema, &machine.coverage),
        )?;
        println!(
            "generated {}",
            machine_model_path(root, &machine.slug).display()
        );

        let mapping_path = machine_mapping_path(root, &machine.slug);
        let existing = fs::read_to_string(&mapping_path).ok();
        let merged = merge_mapping_document(
            existing.as_deref(),
            machine.schema.machine.as_str(),
            &render_machine_mapping_coverage(&machine.schema, &machine.coverage),
        );
        write_generated(&mapping_path, &merged)?;
        println!("updated {}", mapping_path.display());

        let generated_slug = generated_kernel_module_slug(&machine.schema.machine);
        write_generated(
            &generated_kernel_module_path(root, &generated_slug),
            &render_machine_kernel_module(&machine.schema)?,
        )?;
        if let Some(typed_slug) = typed_projections::kernel_module(typed) {
            write_generated(
                &generated_kernel_module_path(root, typed_slug),
                &rendered.kernel,
            )?;
            println!(
                "generated {}",
                generated_kernel_module_path(root, typed_slug).display()
            );
        }
        println!(
            "generated {}",
            generated_kernel_module_path(root, &generated_slug).display()
        );
    }

    for compat in compat_generated_kernel_schemas() {
        let generated_slug = generated_kernel_module_slug(&compat.machine);
        write_generated(
            &mob_generated_machine_module_path(root, &generated_slug),
            &render_machine_kernel_module(&compat)?,
        )?;
        println!(
            "generated {}",
            mob_generated_machine_module_path(root, &generated_slug).display()
        );
    }

    for composition in &selection.compositions {
        remove_legacy_authority_path(&composition_authority_path(root, &composition.slug))?;
        let rendered =
            render_typed_composition_artifacts(&composition.schema, &registry.typed_catalog)
                .with_context(|| {
                    format!(
                        "render typed composition artifacts for `{}`",
                        composition.slug
                    )
                })?;
        write_generated(
            &composition_model_path(root, &composition.slug),
            &rendered.model,
        )?;
        write_generated(
            &composition_ci_path(root, &composition.slug),
            &rendered.ci_cfg,
        )?;
        write_generated(
            &composition_deep_path(root, &composition.slug),
            &rendered.deep_cfg,
        )?;
        for witness in &composition.schema.witnesses {
            write_generated(
                &composition_witness_path(root, &composition.slug, witness.name.as_str()),
                rendered
                    .witness_cfgs
                    .get(&composition_witness_cfg_name(witness.name.as_str()))
                    .context("typed composition witness config")?,
            )?;
        }
        write_generated(
            &composition_contract_path(root, &composition.slug),
            &render_composition_contract_markdown(&composition.schema, &composition.coverage),
        )?;
        println!(
            "generated {}",
            composition_model_path(root, &composition.slug).display()
        );

        let mapping_path = composition_mapping_path(root, &composition.slug);
        let existing = fs::read_to_string(&mapping_path).ok();
        let merged = merge_mapping_document(
            existing.as_deref(),
            composition.schema.name.as_str(),
            &render_composition_mapping_coverage(&composition.schema, &composition.coverage),
        );
        write_generated(&mapping_path, &merged)?;
        println!("updated {}", mapping_path.display());

        if let Some(driver_code) = rendered.driver {
            let driver_path = composition_driver_path(root, &composition.schema)?;
            write_generated(&driver_path, &driver_code)?;
            println!("generated {}", driver_path.display());
        }
    }

    if typed_projections::is_full_catalog(selection, &registry) {
        write_generated(
            &typed_projections::provenance_path(root),
            &typed_projections::render_catalog_provenance(root, &registry)?,
        )?;
        println!(
            "generated {}",
            typed_projections::provenance_path(root).display()
        );
    }
    Ok(())
}

fn machine_verify_at_root(
    root: &Path,
    selection: &Selection,
    args: &VerifyArgs,
    budget: TlcRunBudget,
    skip_tlc_compositions: &BTreeSet<String>,
) -> Result<()> {
    ensure_no_drift(root, selection)?;

    if args.skip_tlc {
        for machine in &selection.machines {
            println!("machine: {}", machine.schema.machine);
        }
        for composition in &selection.compositions {
            println!("composition: {}", composition.schema.name);
        }
    } else {
        run_tlc_lane(
            root,
            selection,
            args.profile,
            args.exclusivity,
            budget,
            skip_tlc_compositions,
        )?;
    }

    if args.skip_cargo_tests {
        println!("skipping Cargo-backed machine kernel/owner tests");
    } else {
        run_generated_kernel_tests(root)?;
        for machine in &selection.machines {
            run_machine_owner_tests(root, machine)?;
        }
    }

    Ok(())
}

/// One independent TLC run of the lane, in fixed lane order: every machine,
/// then per composition its main sweep (unless skipped) and its witnesses.
#[derive(Debug, Clone, Copy)]
enum LaneJob {
    Machine(usize),
    CompositionMain(usize),
    Witness { composition: usize, witness: usize },
}

/// A finished lane job: its captured TLC output and outcome. Witness jobs
/// already include the completion proof in their outcome.
struct LaneJobResult {
    output: String,
    coverage: Result<Option<TlcCoverageSummary>>,
}

/// Run every TLC job of the lane, concurrently within the worker budget, then
/// report outputs and failures in the fixed lane order. A failing job does not
/// cancel the others, every job keeps its own fail-closed per-run cap, and the
/// result fails if any check failed.
fn run_tlc_lane(
    root: &Path,
    selection: &Selection,
    profile: VerifyProfile,
    exclusivity: bool,
    budget: TlcRunBudget,
    skip_tlc_compositions: &BTreeSet<String>,
) -> Result<()> {
    let projections = selection
        .machines
        .iter()
        .map(|machine| typed_projections::TypedCoverage::new(machine.typed_projection()?))
        .collect::<Result<Vec<_>>>()?;
    let baseline = if exclusivity {
        read_exclusivity_baseline(root)?
    } else {
        Vec::new()
    };
    let mut failures = Vec::new();
    let mut jobs = Vec::new();
    for index in 0..selection.machines.len() {
        jobs.push(LaneJob::Machine(index));
    }
    for (index, composition) in selection.compositions.iter().enumerate() {
        if skip_tlc_compositions.contains(&composition.slug) {
            // A skipped broad composition skips only its full sweep; its
            // scripted witnesses are bounded and still run.
            if let Err(err) = ensure_composition_ci_structural_invariants(
                root,
                &composition.slug,
                &composition.schema,
            ) {
                failures.push(format!("composition {}: {err:#}", composition.schema.name));
            }
        } else {
            jobs.push(LaneJob::CompositionMain(index));
        }
        for witness in 0..composition.schema.witnesses.len() {
            jobs.push(LaneJob::Witness {
                composition: index,
                witness,
            });
        }
    }

    let (concurrency, job_budget) = budget.split_for_jobs(jobs.len());
    eprintln!(
        "machine-verify: {} TLC job(s), {concurrency} concurrent x {} worker(s){}{}",
        jobs.len(),
        job_budget.workers,
        job_budget
            .gc_threads
            .map(|gc| format!(", {gc} GC thread(s)"))
            .unwrap_or_default(),
        job_budget
            .heap_mb
            .map(|mb| format!(", -Xmx{mb}m"))
            .unwrap_or_default(),
    );
    let results = run_lane_jobs(&jobs, concurrency, |job| match *job {
        LaneJob::Machine(index) => {
            let machine = &selection.machines[index];
            let projection = &projections[index];
            let original_dir = machine_dir(root, &machine.slug);
            // Only the canonical main invocation may use an admitted schedule.
            // Supplemental profiles below continue to read the original files.
            let prepared = exclusivity.then(|| {
                guard_prefix_artifacts::prepare_typed(&original_dir, &machine.typed_schema, profile)
            });
            let prepared = match prepared {
                Some(Ok(directory)) => directory,
                Some(Err(error)) => {
                    eprintln!(
                        "guard-prefix admission: {} uses original inputs: {error:#}",
                        machine.slug
                    );
                    None
                }
                None => None,
            };
            let mut capture = guard_prefix_artifacts::dispatch_verified(prepared.as_ref(), || {
                run_tlc_capture(
                    prepared
                        .as_ref()
                        .map_or(original_dir.as_path(), |directory| directory.path()),
                    &machine.slug,
                    machine_profile_config(profile, exclusivity),
                    profile,
                    job_budget,
                    machine_requires_transition_coverage(projection, profile)
                        || (exclusivity
                            && (has_unresolved_exclusivity_pairs(&machine.schema, &baseline)
                                || (matches!(profile, VerifyProfile::Ci)
                                    && matches!(
                                        machine.schema.machine.as_str(),
                                        "MobMachine" | "WorkDeclaredRowsLifecycleMachine"
                                    )))),
                )
            })
            .unwrap_or_else(|error| TlcCapture {
                output: format!("guard-prefix verification refused TLC dispatch: {error:#}\n"),
                result: Err(error),
            });
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "WorkGraphLifecycleMachine"
                && capture.result.is_ok()
            {
                let witness = run_workgraph_claim_witness(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep the baseline domain census distinct from this additional
                // profile. Its action evidence is merged only after it passes.
                for line in witness.output.lines() {
                    capture.output.push_str("[WorkGraph claim witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("claim witness coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness = live_context_deferral::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep the original payload-domain census separate from the
                // explicit-payload witness. Only successful action hits join.
                for line in witness.output.lines() {
                    capture.output.push_str("[Context deferral witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("context-deferral coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness = recovery_cancellation::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep the original payload-domain census separate from the
                // explicit-payload witness. Only successful action hits join.
                for line in witness.output.lines() {
                    capture.output.push_str("[Recovery cancellation witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage =
                        witness.result?.context("recovery-cancellation coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness =
                    image_terminal::run(&machine_dir(root, &machine.slug), projection, job_budget);
                // Keep the original payload-domain census separate from the
                // explicit-payload witness. Only successful action hits join.
                for line in witness.output.lines() {
                    capture.output.push_str("[Image terminal witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("image-terminal coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness =
                    image_admission::run(&machine_dir(root, &machine.slug), projection, job_budget);
                // The original payload-domain census remains unchanged.
                for line in witness.output.lines() {
                    capture.output.push_str("[Image admission witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("image-admission coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness =
                    live_token::run(&machine_dir(root, &machine.slug), projection, job_budget);
                // The original payload-domain census remains unchanged.
                for line in witness.output.lines() {
                    capture.output.push_str("[Live token witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("live-token coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness = run_start_release::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // The original payload-domain census remains unchanged.
                for line in witness.output.lines() {
                    capture.output.push_str("[Run-start release witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("run-start-release coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness =
                    routing_handoff::run(&machine_dir(root, &machine.slug), projection, job_budget);
                // The original payload-domain census remains unchanged.
                for line in witness.output.lines() {
                    capture.output.push_str("[Routing handoff witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("routing-handoff coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "DetachedJobMachine"
                && capture.result.is_ok()
            {
                let witness = detached_delivery::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Preserve the original domain census. Only successful action
                // evidence from the additional profile joins its counters.
                for line in witness.output.lines() {
                    capture.output.push_str("[Detached delivery witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("delivery witness coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MeerkatMachine"
                && capture.result.is_ok()
            {
                let witness = run_meerkat_rotation_witness(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Supplemental domains must not alter the canonical census.
                for line in witness.output.lines() {
                    capture.output.push_str("[Meerkat rotation witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("rotation witness coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MobMachine"
                && capture.result.is_ok()
            {
                let witness = mob_member_removal::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep explicit-input reachability separate from the canonical
                // domain census; merge only successful checked-action evidence.
                for line in witness.output.lines() {
                    capture.output.push_str("[Mob member-removal witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("member-removal coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MobMachine"
                && capture.result.is_ok()
            {
                let witness = submit_rejection::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep explicit-input reachability separate from the canonical
                // domain census; merge only successful checked-action evidence.
                for line in witness.output.lines() {
                    capture.output.push_str("[Submit rejection witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness.result?.context("submit-rejection coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MobMachine"
                && capture.result.is_ok()
            {
                let witness = mob_remote_turn_custody::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep explicit-input reachability separate from the canonical
                // domain census; merge only successful checked-action evidence.
                for line in witness.output.lines() {
                    capture.output.push_str("[Remote-turn custody witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage =
                        witness.result?.context("remote-turn custody coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MobMachine"
                && capture.result.is_ok()
            {
                let witness = mob_placed_completion_custody::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep explicit-input reachability separate from the canonical
                // domain census; merge only successful checked-action evidence.
                for line in witness.output.lines() {
                    capture
                        .output
                        .push_str("[Placed-completion custody witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage = witness
                        .result?
                        .context("placed-completion custody coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            if exclusivity
                && matches!(profile, VerifyProfile::Ci)
                && machine.schema.machine.as_str() == "MobMachine"
                && capture.result.is_ok()
            {
                let witness = mob_placed_kickoff_custody::run(
                    &machine_dir(root, &machine.slug),
                    projection,
                    job_budget,
                );
                // Keep explicit-input reachability separate from the canonical
                // domain census; merge only successful checked-action evidence.
                for line in witness.output.lines() {
                    capture.output.push_str("[Placed-kickoff custody witness] ");
                    capture.output.push_str(line);
                    capture.output.push('\n');
                }
                capture.result = capture.result.and_then(|mut coverage| {
                    let witness_coverage =
                        witness.result?.context("placed-kickoff custody coverage")?;
                    merge_tlc_coverage(
                        coverage.get_or_insert_with(TlcCoverageSummary::default),
                        Some(&witness_coverage),
                    );
                    Ok(coverage)
                });
            }
            capture.result = capture.result.and_then(|mut coverage| {
                if exclusivity
                    && matches!(profile, VerifyProfile::Ci)
                    && machine.schema.machine.as_str() == "MobMachine"
                {
                    ensure_mob_kickoff_exclusivity_coverage(
                        projection,
                        coverage
                            .as_ref()
                            .context("Mob kickoff TLC counters missing")?,
                    )?;
                }
                if exclusivity
                    && matches!(profile, VerifyProfile::Ci)
                    && machine.schema.machine.as_str() == "WorkDeclaredRowsLifecycleMachine"
                {
                    ensure_work_declared_release_coverage(
                        projection,
                        coverage
                            .as_ref()
                            .context("declared-rows release TLC counters missing")?,
                    )?;
                }
                if exclusivity && let Some(coverage) = &mut coverage {
                    credit_machine_exclusivity_coverage(projection, coverage)?;
                }
                Ok(coverage)
            });
            guard_prefix_artifacts::finish(prepared, &mut capture);
            LaneJobResult {
                output: capture.output,
                coverage: capture.result,
            }
        }
        LaneJob::CompositionMain(index) => {
            let composition = &selection.compositions[index];
            let capture = run_tlc_capture(
                &composition_dir(root, &composition.slug),
                &composition.slug,
                lane_profile_config(profile),
                profile,
                job_budget,
                matches!(profile, VerifyProfile::Deep),
            );
            LaneJobResult {
                output: capture.output,
                coverage: capture.result,
            }
        }
        LaneJob::Witness {
            composition,
            witness,
        } => {
            let composition = &selection.compositions[composition];
            let witness = &composition.schema.witnesses[witness];
            let (output, result) =
                verify_composition_witness_capture(root, composition, witness, job_budget);
            LaneJobResult {
                output,
                coverage: result.map(Some),
            }
        }
    });
    let mut results = jobs.iter().zip(results).collect::<Vec<_>>().into_iter();

    for (machine, projection) in selection.machines.iter().zip(&projections) {
        println!("machine: {}", machine.schema.machine);
        let Some((_, result)) = results.next() else {
            bail!("lane result missing for machine {}", machine.schema.machine);
        };
        print!("{}", result.output);
        if exclusivity {
            match exclusivity_domain_census(&machine.schema, &baseline, &result.output) {
                Ok(census) => {
                    println!(
                        "exclusivity payload-domain eligibility: {}: {} unresolved pairs, {} eligible, {} blocked by empty domains (not a reachability proof)",
                        machine.schema.machine,
                        census.total,
                        census.total - census.empty,
                        census.empty
                    );
                    if let Err(err) =
                        check_exclusivity_domain_ratchet(&machine.schema, profile, &census)
                    {
                        failures.push(format!("machine {}: {err:#}", machine.schema.machine));
                    }
                }
                Err(err) => failures.push(format!("machine {}: {err:#}", machine.schema.machine)),
            }
            match result.coverage.as_ref().ok().and_then(Option::as_ref) {
                Some(coverage) => {
                    let census = exclusivity_action_census(&machine.schema, &baseline, coverage);
                    println!(
                        "exclusivity action-firing census: {}: {} unresolved pairs, {} with at least one arm firing, {} with both, {} with neither (aggregate action coverage, not phase-specific)",
                        machine.schema.machine,
                        census.total,
                        census.total - census.neither,
                        census.both,
                        census.neither
                    );
                    if let Err(err) =
                        check_exclusivity_action_ratchet(&machine.schema, profile, &census)
                    {
                        failures.push(format!("machine {}: {err:#}", machine.schema.machine));
                    }
                }
                None if !has_unresolved_exclusivity_pairs(&machine.schema, &baseline) => {
                    println!(
                        "exclusivity action-firing census: {}: no unresolved baseline pairs; additional action counters not required",
                        machine.schema.machine
                    );
                }
                None => failures.push(format!(
                    "machine {}: companion action coverage missing",
                    machine.schema.machine
                )),
            }
        }
        match result.coverage {
            Ok(Some(coverage)) if machine_requires_transition_coverage(projection, profile) => {
                if let Err(err) = ensure_machine_transition_coverage(&machine.schema, &coverage) {
                    failures.push(format!("machine {}: {err:#}", machine.schema.machine));
                }
            }
            Ok(None) if machine_requires_transition_coverage(projection, profile) => {
                failures.push(format!(
                    "machine {}: required TLC action coverage missing",
                    machine.schema.machine
                ));
            }
            Ok(_) => {}
            Err(err) => failures.push(format!("machine {}: {err:#}", machine.schema.machine)),
        }
    }

    for composition in &selection.compositions {
        println!("composition: {}", composition.schema.name);
        let skip_full_sweep = skip_tlc_compositions.contains(&composition.slug);
        let mut aggregated_coverage = TlcCoverageSummary::default();
        let mut main_ok = true;
        let mut main_distinct_states = None;
        if skip_full_sweep {
            println!(
                "skipping full TLC for broad composition {} after drift and ci.cfg structural-invariant validation; its witnesses still run",
                composition.schema.name
            );
        } else {
            let Some((_, result)) = results.next() else {
                bail!(
                    "lane result missing for composition {}",
                    composition.schema.name
                );
            };
            print!("{}", result.output);
            main_distinct_states = parse_tlc_distinct_states(&result.output);
            match result.coverage {
                Ok(coverage) => aggregated_coverage = coverage.unwrap_or_default(),
                Err(err) => {
                    main_ok = false;
                    failures.push(format!("composition {}: {err:#}", composition.schema.name));
                }
            }
        }
        // A witness credits its declared routes and scheduler rules only after
        // TLC proves its script completed (see `verify_composition_witness`).
        let mut witness_covered_routes = BTreeSet::new();
        let mut witness_covered_scheduler_rules = BTreeSet::new();
        let mut witness_failures = Vec::new();
        let mut completed_witnesses = 0;
        for witness in &composition.schema.witnesses {
            let Some((_, result)) = results.next() else {
                bail!(
                    "lane result missing for witness {} of composition {}",
                    witness.name,
                    composition.schema.name
                );
            };
            print!("{}", result.output);
            match result.coverage {
                Ok(coverage) => {
                    completed_witnesses += 1;
                    merge_tlc_coverage(&mut aggregated_coverage, coverage.as_ref());
                    witness_covered_routes.extend(
                        witness
                            .expected_routes
                            .iter()
                            .map(|r| r.as_str().to_owned()),
                    );
                    witness_covered_scheduler_rules.extend(
                        witness
                            .expected_scheduler_rules
                            .iter()
                            .map(composition_scheduler_coverage_operator_name),
                    );
                }
                Err(err) => witness_failures.push(format!("{err:#}")),
            }
        }
        if !witness_failures.is_empty() {
            failures.push(format!(
                "{} witness(es) of composition {} did not prove completion:\n{}",
                witness_failures.len(),
                composition.schema.name,
                witness_failures
                    .iter()
                    .map(|failure| format!("  - {failure}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if main_ok
            && witness_failures.is_empty()
            && let Err(err) = ensure_composition_positive_coverage(
                composition.schema.name.as_str(),
                main_distinct_states,
                completed_witnesses,
            )
        {
            failures.push(format!("{err:#}"));
        }
        // Every declared route must fire in every profile. The Deep zero-hit
        // audit below covers routes for a full main sweep, so this check runs
        // wherever that audit does not: the Ci profile, or a skipped sweep.
        if main_ok
            && witness_failures.is_empty()
            && (matches!(profile, VerifyProfile::Ci) || skip_full_sweep)
            && let Err(err) = ensure_composition_routes_fired(
                &composition.schema,
                &aggregated_coverage,
                &witness_covered_routes,
            )
        {
            failures.push(format!("{err:#}"));
        }
        // The zero-hit audit needs the main sweep's coverage and every witness.
        if matches!(profile, VerifyProfile::Deep)
            && !skip_full_sweep
            && main_ok
            && witness_failures.is_empty()
            && let Err(err) = ensure_composition_coverage(
                &composition.schema,
                &aggregated_coverage,
                &witness_covered_routes,
                &witness_covered_scheduler_rules,
            )
        {
            failures.push(format!("composition {}: {err:#}", composition.schema.name));
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        bail!(
            "{} TLC check(s) failed (lane order):\n{}",
            failures.len(),
            failures
                .iter()
                .map(|failure| format!("- {failure}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}

fn machine_profile_config(profile: VerifyProfile, exclusivity: bool) -> &'static str {
    match (profile, exclusivity) {
        (VerifyProfile::Ci, true) => "exclusivity-ci.cfg",
        (VerifyProfile::Deep, true) => "exclusivity-deep.cfg",
        (_, false) => lane_profile_config(profile),
    }
}

const WORKGRAPH_CLAIM_WITNESS_ACTIONS: &[&str] = &[
    "ClaimOpen",
    "ClassifyConfirmationAdmissionEvidenceKindInProgress",
    "ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress",
    "ClassifyConfirmationAdmissionPrincipalRequiredInProgress",
    "ClassifyConfirmationAdmissionSelfAttestEmptyInProgress",
    "ClassifyConfirmationAdmissionSupervisorMismatchInProgress",
];

// Keep both release paths covered after the structural checker closes the
// machine's last unresolved pair. A static proof is not reachability evidence.
fn ensure_work_declared_release_coverage(
    schema: &impl ExclusivityProjection,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let wrappers = machine_exclusivity_transition_names(schema)?;
    for action in ["ReleaseOwed", "ReleaseRows"] {
        let wrapper = wrappers.get(action).with_context(|| {
            format!("declared-rows release action {action} missing from catalog")
        })?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("declared-rows release did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

fn ensure_mob_kickoff_exclusivity_coverage(
    schema: &impl ExclusivityProjection,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let wrappers = machine_exclusivity_transition_names(schema)?;
    for action in ["KickoffMarkStarting", "KickoffMarkStartingReplayRunning"] {
        let wrapper = wrappers
            .get(action)
            .with_context(|| format!("Mob kickoff action {action} missing from the catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("Mob kickoff did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

/// A supplemental profile, not a replacement for the canonical CI sweep.
/// One typed principal sample lets Create/Claim reach InProgress. Two steps
/// suffice to examine the confirmation guards there, including the ambiguity
/// witness that does not consume an original model step.
fn workgraph_claim_profile(model: &str, companion: &str, config: &str) -> Result<(String, String)> {
    const OWNERS: &str = "ExclusivityClaimWitnessOwnerValues";
    const BOUND: &str = "ExclusivityClaimWitnessStateConstraint";
    for name in [OWNERS, BOUND] {
        if [model, companion].iter().any(|source| {
            source
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|identifier| identifier == name)
        }) {
            bail!("claim witness operator collides with generated identifier {name}");
        }
    }
    let mut config = config.to_owned();
    for (from, to) in [
        (
            "  WorkOwnerKeyValues <- WorkOwnerKeyValuesCi\n",
            format!("  WorkOwnerKeyValues <- {OWNERS}\n"),
        ),
        ("  CiStateConstraint\n", format!("  {BOUND}\n")),
    ] {
        if config.matches(from).count() != 1 {
            bail!("claim witness requires exactly one config anchor {from:?}");
        }
        config = config.replacen(from, &to, 1);
    }
    let (body, footer) = companion
        .trim_end()
        .rsplit_once('\n')
        .context("claim witness companion has no module footer")?;
    if footer.len() < 4 || !footer.bytes().all(|byte| byte == b'=') {
        bail!("claim witness companion has an invalid module footer");
    }
    // Take the sample from the generated typed domain. No guard, action,
    // initializer or original invariant is rewritten by this profile.
    let companion = format!(
        "{body}\n\n{OWNERS} == LET owners == {{owner \\in WorkOwnerKeyValuesDeep : owner.kind = \"Principal\"}} IN IF owners = {{}} THEN {{}} ELSE {{CHOOSE owner \\in owners : TRUE}}\n{BOUND} == CiStateConstraint /\\ model_step_count <= 2\n{footer}\n"
    );
    Ok((companion, config))
}

fn ensure_workgraph_claim_witness_coverage(
    schema: &impl ExclusivityProjection,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let wrappers = machine_exclusivity_transition_names(schema)?;
    for action in WORKGRAPH_CLAIM_WITNESS_ACTIONS {
        let wrapper = wrappers
            .get(*action)
            .with_context(|| format!("claim witness action {action} missing from the catalog"))?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("claim witness did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

fn run_workgraph_claim_witness(
    machine_dir: &Path,
    schema: &impl ExclusivityProjection,
    budget: TlcRunBudget,
) -> TlcCapture {
    let dir = match verification_metadir("workgraph-claim-witness-inputs", VerifyProfile::Ci) {
        Ok(dir) => dir,
        Err(error) => {
            return TlcCapture {
                output: String::new(),
                result: Err(error),
            };
        }
    };
    let mut output = String::new();
    let result = (|| {
        fs::create_dir_all(&dir)?;
        let model = fs::read_to_string(machine_dir.join("model.tla"))?;
        let companion = fs::read_to_string(machine_dir.join("exclusivity.tla"))?;
        let config = fs::read_to_string(machine_dir.join("exclusivity-ci.cfg"))?;
        let (companion, config) = workgraph_claim_profile(&model, &companion, &config)?;
        fs::write(dir.join("model.tla"), model)?;
        fs::write(dir.join("exclusivity.tla"), companion)?;
        fs::write(dir.join("exclusivity-ci.cfg"), config)?;
        let capture = run_tlc_capture(
            &dir,
            "workgraph-claim-witness",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            TlcRunBudget {
                cap: budget.cap.min(Duration::from_mins(15)),
                ..budget
            },
            true,
        );
        output = capture.output;
        let coverage = capture
            .result?
            .context("claim witness TLC counters missing")?;
        ensure_workgraph_claim_witness_coverage(schema, &coverage)?;
        output.push_str("claim witness: ClaimOpen and all five InProgress confirmation guards generated checked successors\n");
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: claim witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

// These named successor requirements are independent of the static baseline.
// Every phase is entered through original actions from the original Init.
// The witness binds no runtime, so the arms that take it to Retired and to
// Destroyed are the unbound ones.
fn meerkat_rotation_witness_actions() -> BTreeSet<String> {
    let mut actions = [
        "Initialize",
        "RegisterSessionIdle",
        "EnsureSessionWithExecutorIdle",
        "PrepareIdle",
        "RuntimeExecutorExitedFromIdle",
        "RetireRequestedFromIdleUnbound",
        "DestroyUnbound",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect::<BTreeSet<_>>();
    for phase in [
        "Idle",
        "Attached",
        "Running",
        "Retired",
        "Stopped",
        "Destroyed",
    ] {
        for stem in [
            "SubmitSupervisorRotationExistingPending",
            "SubmitSupervisorRotationExistingCompleted",
            "SubmitSupervisorRotationExistingRejected",
            "SubmitSupervisorRotationConflict",
            "SubmitSupervisorRotationUnavailable",
            "SupervisorRotationPreviousRevoked",
            "SupervisorRotationNextPublished",
            "ObserveSupervisorRotationPreviousRevokePending",
            "ObserveSupervisorRotationNextPublishPending",
            "ObserveSupervisorRotationCompleted",
            "ObserveSupervisorRotationRejected",
            "ObserveSupervisorRotationNotFound",
            "SupervisorTrustEdgePublished",
        ] {
            actions.insert(format!("{stem}{phase}"));
        }
        if phase != "Destroyed" {
            actions.insert(format!("BindSupervisor{phase}"));
        }
        if matches!(phase, "Idle" | "Attached" | "Running") {
            for stem in [
                "SubmitSupervisorRotationNew",
                "SubmitSupervisorRotationAdoptCurrent",
                "SubmitSupervisorRotationPersistPreflightRejected",
                "SubmitSupervisorRotationPersistRejected",
            ] {
                actions.insert(format!("{stem}{phase}"));
            }
        }
    }
    actions
}

/// Restrict scheduling only. In particular, retain every sibling's guard and
/// every checked action body, including competitors absent from this Next.
/// The generated disjuncts occupy one line each; reject drift in that format.
fn project_exclusivity_next(companion: &str, actions: &BTreeSet<String>) -> Result<String> {
    const ANCHOR: &str = "\nExclusivityNext ==\n";
    if companion.matches(ANCHOR).count() != 1 || actions.is_empty() {
        bail!("rotation witness requires one Next anchor and nonempty actions");
    }
    let (prefix, rest) = companion.split_once(ANCHOR).context("Next anchor")?;
    let (next, suffix) = rest.split_once("\n\n").context("Next end anchor")?;
    let mut found = BTreeSet::new();
    let mut selected = Vec::new();
    let mut terminal = 0;
    for line in next.lines() {
        if !line.starts_with("    \\/ ") {
            bail!("rotation witness requires one-line generated Next disjuncts");
        }
        if line == "    \\/ ExclusivityTerminalStutter" {
            terminal += 1;
            selected.push(line);
            continue;
        }
        let wrappers = line
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|name| name.starts_with("Checked_"))
            .collect::<Vec<_>>();
        if wrappers.len() != 1 {
            bail!("rotation witness Next disjunct must call exactly one checked action");
        }
        if actions.contains(wrappers[0]) {
            if !found.insert(wrappers[0].to_owned()) {
                bail!("rotation witness duplicate Next action {}", wrappers[0]);
            }
            selected.push(line);
        }
    }
    if terminal != 1 || found != *actions {
        bail!("rotation witness missing selected Next action or terminal stutter");
    }
    Ok(format!(
        "{prefix}{ANCHOR}{}\n\n{suffix}",
        selected.join("\n")
    ))
}

/// A six-step supplement to the unchanged full CI sweep. Original lifecycle
/// actions reach every phase; in Running, initialization/registration/preparation
/// followed by binding/submission/revocation acknowledgement reaches the pending
/// publication state at step six, whose outgoing actions TLC then examines.
/// The original Deep bounds still apply. The three singleton payload samples
/// are represented in the generated Deep domains.
fn meerkat_rotation_profile(
    schema: &impl ExclusivityProjection,
    model: &str,
    companion: &str,
    config: &str,
) -> Result<(String, String)> {
    const BOUND: &str = "ExclusivityRotationWitnessStateConstraint";
    if [model, companion].iter().any(|source| {
        source
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|identifier| identifier == BOUND)
    }) {
        bail!("rotation witness operator collides with generated identifier {BOUND}");
    }
    let mut config = config.to_owned();
    for (from, to) in [
        (
            "  StringValues = {}\n",
            "  StringValues = {\"sessionid_1\"}\n".to_owned(),
        ),
        (
            "  SessionIdValues = {}\n",
            "  SessionIdValues = {\"sessionid_1\"}\n".to_owned(),
        ),
        (
            "  RunIdValues = {}\n",
            "  RunIdValues = {\"runid_1\"}\n".to_owned(),
        ),
        ("  CiStateConstraint\n", format!("  {BOUND}\n")),
    ] {
        if config.matches(from).count() != 1 {
            bail!("rotation witness requires exactly one config anchor {from:?}");
        }
        config = config.replacen(from, &to, 1);
    }
    let wrappers = machine_exclusivity_transition_names(schema)?;
    let actions = meerkat_rotation_witness_actions()
        .iter()
        .map(|action| {
            wrappers.get(action).cloned().with_context(|| {
                format!("rotation witness action {action} missing from the catalog")
            })
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let companion = project_exclusivity_next(companion, &actions)?;
    let (body, footer) = companion
        .trim_end()
        .rsplit_once('\n')
        .context("rotation witness companion has no module footer")?;
    if footer.len() < 4 || !footer.bytes().all(|byte| byte == b'=') {
        bail!("rotation witness companion has an invalid module footer");
    }
    Ok((
        format!("{body}\n\n{BOUND} == DeepStateConstraint /\\ model_step_count <= 6\n{footer}\n"),
        config,
    ))
}

fn ensure_meerkat_rotation_witness_coverage(
    schema: &impl ExclusivityProjection,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let wrappers = machine_exclusivity_transition_names(schema)?;
    for action in meerkat_rotation_witness_actions() {
        let wrapper = wrappers.get(&action).with_context(|| {
            format!("rotation witness action {action} missing from the catalog")
        })?;
        if coverage
            .counts_by_operator
            .get(wrapper)
            .is_none_or(|counts| counts.evaluations == 0)
        {
            bail!("rotation witness did not generate a checked successor for {action}");
        }
    }
    Ok(())
}

// Hosted runs of the full rotation witness took up to 153s, and three
// more hit 180s with the queue still draining (nightly 50953789003).
// Give both positive checks the same headroom, subject to the caller's cap.
const MEERKAT_ROTATION_WITNESS_CAP: Duration = Duration::from_mins(5);

fn run_meerkat_rotation_witness(
    machine_dir: &Path,
    schema: &impl ExclusivityProjection,
    budget: TlcRunBudget,
) -> TlcCapture {
    let dir = match verification_metadir("meerkat-rotation-witness-inputs", VerifyProfile::Ci) {
        Ok(dir) => dir,
        Err(error) => {
            return TlcCapture {
                output: String::new(),
                result: Err(error),
            };
        }
    };
    let mut output = String::new();
    let result = (|| {
        fs::create_dir_all(&dir)?;
        let model = fs::read_to_string(machine_dir.join("model.tla"))?;
        let companion = fs::read_to_string(machine_dir.join("exclusivity.tla"))?;
        let config = fs::read_to_string(machine_dir.join("exclusivity-ci.cfg"))?;
        let (companion, config) = meerkat_rotation_profile(schema, &model, &companion, &config)?;
        fs::write(dir.join("model.tla"), model)?;
        fs::write(dir.join("exclusivity.tla"), companion)?;
        fs::write(dir.join("exclusivity-ci.cfg"), config)?;
        let capture = run_tlc_capture(
            &dir,
            "meerkat-rotation-witness",
            "exclusivity-ci.cfg",
            VerifyProfile::Ci,
            TlcRunBudget {
                cap: budget.cap.min(MEERKAT_ROTATION_WITNESS_CAP),
                ..budget
            },
            true,
        );
        output = capture.output;
        let coverage = capture
            .result?
            .context("rotation witness TLC counters missing")?;
        ensure_meerkat_rotation_witness_coverage(schema, &coverage)?;
        output.push_str(&format!(
            "rotation witness: all {} required checked actions generated successors\n",
            meerkat_rotation_witness_actions().len()
        ));
        Ok(Some(coverage))
    })();
    if dir.exists()
        && let Err(error) = fs::remove_dir_all(&dir)
    {
        output.push_str(&format!(
            "warning: rotation witness cleanup failed: {error:#}\n"
        ));
    }
    TlcCapture { output, result }
}

fn lane_profile_config(profile: VerifyProfile) -> &'static str {
    match profile {
        VerifyProfile::Ci => "ci.cfg",
        VerifyProfile::Deep => "deep.cfg",
    }
}

/// Run `jobs` on at most `concurrency` threads and return their results in job
/// order, whatever order they finish in. Progress goes to stderr as jobs end.
fn run_lane_jobs<F>(jobs: &[LaneJob], concurrency: usize, run: F) -> Vec<LaneJobResult>
where
    F: Fn(&LaneJob) -> LaneJobResult + Sync,
{
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let slots = Mutex::new(
        (0..jobs.len())
            .map(|_| None)
            .collect::<Vec<Option<LaneJobResult>>>(),
    );
    std::thread::scope(|scope| {
        for _ in 0..concurrency.clamp(1, jobs.len().max(1)) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::SeqCst);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let started = Instant::now();
                    let result = run(job);
                    let finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                    eprintln!(
                        "machine-verify: [{finished}/{}] {job:?} {} in {}s",
                        jobs.len(),
                        if result.coverage.is_ok() {
                            "ok"
                        } else {
                            "FAILED"
                        },
                        started.elapsed().as_secs()
                    );
                    if let Ok(mut slots) = slots.lock() {
                        slots[index] = Some(result);
                    }
                }
            });
        }
    });
    slots
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|slot| {
            slot.unwrap_or_else(|| LaneJobResult {
                output: String::new(),
                coverage: Err(anyhow!("lane job produced no result")),
            })
        })
        .collect()
}

fn ensure_composition_ci_structural_invariants(
    root: &Path,
    slug: &str,
    schema: &CompositionSchema,
) -> Result<()> {
    let expected = schema
        .invariants
        .iter()
        .filter(|invariant| invariant.kind.is_structural())
        .map(|invariant| invariant.name.as_str())
        .collect::<Vec<_>>();
    if expected.is_empty() {
        return Ok(());
    }

    let path = composition_ci_path(root, slug);
    let cfg = fs::read_to_string(&path)
        .with_context(|| format!("read composition ci.cfg {}", path.display()))?;
    let missing = expected
        .into_iter()
        .filter(|name| !cfg.lines().any(|line| line.trim() == *name))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if missing.is_empty() {
        return Ok(());
    }

    bail!(
        "composition {} is skipped for full TLC but its ci.cfg omits structural invariants:\n{}",
        schema.name,
        missing
            .into_iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn ensure_no_drift(root: &Path, selection: &Selection) -> Result<()> {
    let mut mismatches = collect_drift_mismatches(root, selection)?;
    mismatches.extend(collect_coverage_anchor_mismatches(root, selection));
    mismatches.extend(collect_machine_inventory_mismatches(root)?);
    mismatches.extend(collect_production_machine_owner_relation_mismatches(root)?);
    mismatches.extend(collect_generated_kernel_boundary_mismatches(root)?);
    mismatches.extend(collect_authority_language_mismatches(root)?);
    mismatches.extend(collect_stale_cfg_mismatches(root)?);
    mismatches.extend(collect_peer_response_terminal_projection_mismatches(root)?);
    mismatches.extend(collect_direct_flow_reducer_transition_mismatches(root)?);
    mismatches.extend(collect_mob_runtime_catalog_command_gate_mismatches(root)?);

    if !mismatches.is_empty() {
        bail!(
            "machine authority drift detected:\n{}",
            mismatches
                .into_iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    Ok(())
}

pub fn collect_drift_mismatches(root: &Path, selection: &Selection) -> Result<Vec<String>> {
    let mut mismatches = Vec::new();
    let registry = CanonicalRegistry::load();
    let kernel_export_schemas = generated_kernel_export_schemas(&registry);

    for machine in &selection.machines {
        collect_legacy_authority_mismatch(
            &machine_authority_path(root, &machine.slug),
            &mut mismatches,
        );
        let typed = machine.typed_projection()?;
        let rendered = render_typed_machine_artifacts(typed)
            .with_context(|| format!("render typed machine artifacts for `{}`", machine.slug))?;
        let artifacts = &rendered.verification;
        compare_generated(
            &machine_model_path(root, &machine.slug),
            &artifacts.model,
            &mut mismatches,
        )?;
        compare_generated(
            &machine_ci_path(root, &machine.slug),
            &rendered.ci_cfg,
            &mut mismatches,
        )?;
        compare_generated(
            &machine_deep_path(root, &machine.slug),
            &rendered.deep_cfg,
            &mut mismatches,
        )?;
        let dir = machine_dir(root, &machine.slug);
        compare_generated(
            &dir.join(guard_prefix_artifacts::MANIFEST_NAME),
            &guard_prefix_artifacts::render_typed_manifest(typed, artifacts)?,
            &mut mismatches,
        )?;
        compare_generated(
            &dir.join("exclusivity.tla"),
            &artifacts.exclusivity_model,
            &mut mismatches,
        )?;
        for (config, name) in [
            (&artifacts.exclusivity_ci_cfg, "exclusivity-ci.cfg"),
            (&artifacts.exclusivity_deep_cfg, "exclusivity-deep.cfg"),
        ] {
            compare_generated(&dir.join(name), config, &mut mismatches)?;
        }
        compare_generated(
            &machine_contract_path(root, &machine.slug),
            &render_machine_contract_markdown(&machine.schema, &machine.coverage),
            &mut mismatches,
        )?;

        let mapping_path = machine_mapping_path(root, &machine.slug);
        let mapping_expected = expected_mapping_document(
            &mapping_path,
            machine.schema.machine.as_str(),
            &render_machine_mapping_coverage(&machine.schema, &machine.coverage),
        )?;
        compare_generated(&mapping_path, &mapping_expected, &mut mismatches)?;
        let generated_slug = generated_kernel_module_slug(&machine.schema.machine);
        compare_generated(
            &generated_kernel_module_path(root, &generated_slug),
            &render_machine_kernel_module(&machine.schema)?,
            &mut mismatches,
        )?;
        if let Some(typed_slug) = typed_projections::kernel_module(typed) {
            compare_generated(
                &generated_kernel_module_path(root, typed_slug),
                &rendered.kernel,
                &mut mismatches,
            )?;
        }
    }

    compare_generated(
        &generated_kernel_mod_path(root),
        &render_generated_kernel_mod_with_typed(&kernel_export_schemas),
        &mut mismatches,
    )?;
    for compat in compat_generated_kernel_schemas() {
        let generated_slug = generated_kernel_module_slug(&compat.machine);
        compare_generated(
            &mob_generated_machine_module_path(root, &generated_slug),
            &render_machine_kernel_module(&compat)?,
            &mut mismatches,
        )?;
    }

    for composition in &selection.compositions {
        collect_legacy_authority_mismatch(
            &composition_authority_path(root, &composition.slug),
            &mut mismatches,
        );
        let rendered =
            render_typed_composition_artifacts(&composition.schema, &registry.typed_catalog)
                .with_context(|| {
                    format!(
                        "render typed composition artifacts for `{}`",
                        composition.slug
                    )
                })?;
        compare_generated(
            &composition_model_path(root, &composition.slug),
            &rendered.model,
            &mut mismatches,
        )?;
        compare_generated(
            &composition_ci_path(root, &composition.slug),
            &rendered.ci_cfg,
            &mut mismatches,
        )?;
        compare_generated(
            &composition_deep_path(root, &composition.slug),
            &rendered.deep_cfg,
            &mut mismatches,
        )?;
        for witness in &composition.schema.witnesses {
            compare_generated(
                &composition_witness_path(root, &composition.slug, witness.name.as_str()),
                rendered
                    .witness_cfgs
                    .get(&composition_witness_cfg_name(witness.name.as_str()))
                    .context("typed composition witness config")?,
                &mut mismatches,
            )?;
        }
        compare_generated(
            &composition_contract_path(root, &composition.slug),
            &render_composition_contract_markdown(&composition.schema, &composition.coverage),
            &mut mismatches,
        )?;

        let mapping_path = composition_mapping_path(root, &composition.slug);
        let mapping_expected = expected_mapping_document(
            &mapping_path,
            composition.schema.name.as_str(),
            &render_composition_mapping_coverage(&composition.schema, &composition.coverage),
        )?;
        compare_generated(&mapping_path, &mapping_expected, &mut mismatches)?;
        if let Some(driver_code) = rendered.driver {
            compare_generated(
                &composition_driver_path(root, &composition.schema)?,
                &driver_code,
                &mut mismatches,
            )?;
        }
    }

    if mismatches.is_empty() && typed_projections::is_full_catalog(selection, &registry) {
        compare_generated(
            &typed_projections::provenance_path(root),
            &typed_projections::render_catalog_provenance(root, &registry)?,
            &mut mismatches,
        )?;
    }
    Ok(mismatches)
}

/// Parse a whole Rust source file and structurally drop every `#[cfg(test)]`
/// item (top-level, nested in `mod`, or impl member) so the production-only
/// contract scanners never see test fixtures — and never fail to parse. The
/// prior approach split the text at the first `#[cfg(test)]`, which truncates
/// an inline `#[cfg(test)] fn` mid-file and yields unbalanced (unparseable)
/// Rust. The full file is always balanced, so it always parses.
fn parse_production_file(contents: &str) -> syn::Result<syn::File> {
    let mut file = syn::parse_file(contents)?;
    strip_cfg_test_items(&mut file.items);
    Ok(file)
}

fn strip_cfg_test_items(items: &mut Vec<syn::Item>) {
    items.retain(|item| !item_attrs(item).iter().any(attr_is_cfg_test));
    for item in items.iter_mut() {
        match item {
            syn::Item::Mod(module) => {
                if let Some((_, inner)) = module.content.as_mut() {
                    strip_cfg_test_items(inner);
                }
            }
            syn::Item::Impl(item_impl) => {
                item_impl.items.retain(|impl_item| {
                    let attrs = match impl_item {
                        syn::ImplItem::Const(inner) => &inner.attrs,
                        syn::ImplItem::Fn(inner) => &inner.attrs,
                        syn::ImplItem::Type(inner) => &inner.attrs,
                        syn::ImplItem::Macro(inner) => &inner.attrs,
                        _ => return true,
                    };
                    !attrs.iter().any(attr_is_cfg_test)
                });
            }
            _ => {}
        }
    }
}

/// The attributes attached to a top-level item, for the variants that can carry
/// a `#[cfg(test)]` gate. Variants that cannot are reported as having none.
fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(inner) => &inner.attrs,
        syn::Item::Enum(inner) => &inner.attrs,
        syn::Item::ExternCrate(inner) => &inner.attrs,
        syn::Item::Fn(inner) => &inner.attrs,
        syn::Item::ForeignMod(inner) => &inner.attrs,
        syn::Item::Impl(inner) => &inner.attrs,
        syn::Item::Macro(inner) => &inner.attrs,
        syn::Item::Mod(inner) => &inner.attrs,
        syn::Item::Static(inner) => &inner.attrs,
        syn::Item::Struct(inner) => &inner.attrs,
        syn::Item::Trait(inner) => &inner.attrs,
        syn::Item::TraitAlias(inner) => &inner.attrs,
        syn::Item::Type(inner) => &inner.attrs,
        syn::Item::Union(inner) => &inner.attrs,
        syn::Item::Use(inner) => &inner.attrs,
        _ => &[],
    }
}

/// `true` for a `#[cfg(test)]` attribute.
fn attr_is_cfg_test(attr: &syn::Attribute) -> bool {
    if !attr.path().is_ident("cfg") {
        return false;
    }
    let mut is_test = false;
    let _ = attr.parse_nested_meta(|meta| {
        if meta.path.is_ident("test") {
            is_test = true;
        }
        Ok(())
    });
    is_test
}

pub fn collect_peer_response_terminal_projection_mismatches(root: &Path) -> Result<Vec<String>> {
    let mut mismatches = Vec::new();
    let boundary_files = [
        "crates/meerkat-runtime/src/accept.rs",
        "crates/meerkat-runtime/src/input.rs",
        "crates/meerkat-runtime/src/runtime_loop.rs",
    ];

    for rel in boundary_files {
        let path = root.join(rel);
        if !path.exists() {
            continue;
        }
        let contents = fs::read_to_string(&path).with_context(|| {
            format!(
                "read peer-response terminal boundary file {}",
                path.display()
            )
        })?;
        // AST node kinds, not file text: the banned terminal-projection
        // *construction* (enum variant path), the handwritten render string
        // *literal*, and the context-key *call* are detected structurally, so
        // a token rename that keeps the banned relationship still fails and a
        // doc/comment mention does not false-positive. We parse the whole
        // (always balanced) file and drop `#[cfg(test)]` items structurally so
        // test fixtures don't trip the production contract — a textual prefix
        // split at `#[cfg(test)]` truncates inline test helpers mid-file and
        // breaks the parse.
        let parsed = parse_production_file(&contents)
            .with_context(|| format!("parse peer-response terminal boundary file {rel}"))?;
        let mut visitor = PeerResponseTerminalProjectionVisitor::new(rel);
        visitor.visit_file(&parsed);
        mismatches.extend(visitor.mismatches);
    }

    let core_projection_owner = root.join("crates/meerkat-core/src/handles.rs");
    if core_projection_owner.exists() {
        let rel = "crates/meerkat-core/src/handles.rs";
        let contents = fs::read_to_string(&core_projection_owner).with_context(|| {
            format!(
                "read peer-response terminal core projection owner {}",
                core_projection_owner.display()
            )
        })?;
        collect_peer_response_terminal_core_fact_mismatches(rel, &contents, &mut mismatches)?;
    }

    let shell_boundary_files = [
        "crates/meerkat-contracts/src/wire/runtime.rs",
        "crates/meerkat-rest/src/lib.rs",
        "crates/meerkat-rpc/src/handlers/event.rs",
        "crates/meerkat-rpc/src/session_runtime.rs",
    ];

    for rel in shell_boundary_files {
        let path = root.join(rel);
        if !path.exists() {
            continue;
        }
        let contents = fs::read_to_string(&path).with_context(|| {
            format!(
                "read peer-response terminal shell boundary file {}",
                path.display()
            )
        })?;
        let parsed = parse_production_file(&contents)
            .with_context(|| format!("parse peer-response terminal shell boundary file {rel}"))?;
        let mut visitor = PeerResponseTerminalShellVisitor::new(rel);
        visitor.visit_file(&parsed);
        mismatches.extend(visitor.mismatches);
    }

    Ok(mismatches)
}

/// Functions whose `peer_name` argument projects a typed terminal identity from
/// the inert presentation string instead of transporting the typed route /
/// display / correlation facts the core already owns.
const PEER_NAME_PROJECTION_CALLS: &[(&str, &str)] = &[
    (
        "PeerResponseTerminalRouteIdentity::parse",
        "terminal route identity projected from peer_name",
    ),
    (
        "PeerResponseTerminalDisplayIdentity::parse",
        "terminal display identity projected from peer_name",
    ),
    (
        "peer_response_terminal_input",
        "terminal input projected from peer_name",
    ),
];

/// AST visitor for the production runtime boundary files. Flags the typed
/// terminal-projection construction, the handwritten terminal render string
/// literal, and the handwritten terminal context-key call.
struct PeerResponseTerminalProjectionVisitor<'a> {
    rel: &'a str,
    mismatches: Vec<String>,
}

impl<'a> PeerResponseTerminalProjectionVisitor<'a> {
    fn new(rel: &'a str) -> Self {
        Self {
            rel,
            mismatches: Vec::new(),
        }
    }

    fn push(&mut self, span: proc_macro2::Span, reason: &str, token: &str) {
        let rel = self.rel;
        let line = span.start().line;
        self.mismatches.push(format!(
            "{rel}:{line}: {reason} `{token}` must route through typed core peer-response terminal facts"
        ));
    }
}

impl<'ast> Visit<'ast> for PeerResponseTerminalProjectionVisitor<'_> {
    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref()
            && path_tail_ident(&path.path).as_deref() == Some("peer_response_terminal_context_key")
        {
            self.push(
                node.span(),
                "handwritten terminal context key projection",
                "peer_response_terminal_context_key(",
            );
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_path(&mut self, node: &'ast syn::Path) {
        if path_tail_pair_is(node, "PeerConversationProjection", "ResponseTerminal") {
            self.push(
                node.span(),
                "direct terminal projection construction",
                "PeerConversationProjection::ResponseTerminal",
            );
        }
        syn::visit::visit_path(self, node);
    }

    fn visit_lit_str(&mut self, node: &'ast syn::LitStr) {
        if node
            .value()
            .contains("[SYSTEM NOTICE][PEER_RESPONSE_TERMINAL]")
        {
            self.push(
                node.span(),
                "handwritten terminal render text",
                "[SYSTEM NOTICE][PEER_RESPONSE_TERMINAL]",
            );
        }
        syn::visit::visit_lit_str(self, node);
    }
}

/// AST visitor for the shell boundary files. Flags a `peer_name: PeerName`
/// identity-bus field declaration and any call that projects a typed terminal
/// identity from a `peer_name` argument.
struct PeerResponseTerminalShellVisitor<'a> {
    rel: &'a str,
    mismatches: Vec<String>,
}

impl<'a> PeerResponseTerminalShellVisitor<'a> {
    fn new(rel: &'a str) -> Self {
        Self {
            rel,
            mismatches: Vec::new(),
        }
    }

    fn push(&mut self, span: proc_macro2::Span, reason: &str, token: &str) {
        let rel = self.rel;
        let line = span.start().line;
        self.mismatches.push(format!(
            "{rel}:{line}: {reason} `{token}` must transport typed route/display/correlation facts"
        ));
    }

    fn check_fields(&mut self, fields: &syn::Fields) {
        // Only a `pub` struct field is the terminal shell identity bus the rule
        // bans. Enum-variant `peer_name` carriers (e.g. the RMAT-exempt
        // WirePersistedInput projection) are a different, allowed shape, so we
        // do not descend into enum variants and we require `pub` here — this
        // preserves the prior `pub peer_name: PeerName` text-scan contract.
        for field in fields {
            let is_pub = matches!(field.vis, syn::Visibility::Public(_));
            let is_peer_name = field
                .ident
                .as_ref()
                .is_some_and(|ident| ident == "peer_name");
            if is_pub && is_peer_name && type_is_named(&field.ty, "PeerName") {
                // Token mirrors the prior text-scan contract (`pub peer_name:
                // PeerName`); the `pub` is what makes this the terminal shell
                // identity bus the rule bans (enum-variant carriers are exempt),
                // so it belongs in the reported token.
                self.push(
                    field.span(),
                    "terminal shell peer_name identity bus",
                    "pub peer_name: PeerName",
                );
            }
        }
    }
}

impl<'ast> Visit<'ast> for PeerResponseTerminalShellVisitor<'_> {
    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        self.check_fields(&node.fields);
        syn::visit::visit_item_struct(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref() {
            for (banned_callee, reason) in PEER_NAME_PROJECTION_CALLS {
                // Match on the path *tail* so a fully-qualified callee
                // (`meerkat_runtime::peer_response_terminal_input`,
                // `crate::..::PeerResponseTerminalRouteIdentity::parse`) is
                // recognized regardless of import/qualification style.
                if path_tail_matches(&path.path, banned_callee)
                    && call_args_reference_peer_name(&node.args)
                {
                    self.push(node.span(), reason, banned_callee);
                }
            }
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// `true` when any call argument reads `peer_name` (by value or by reference).
fn call_args_reference_peer_name(
    args: &syn::punctuated::Punctuated<syn::Expr, syn::token::Comma>,
) -> bool {
    args.iter().any(expr_references_peer_name)
}

fn expr_references_peer_name(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Reference(reference) => expr_references_peer_name(&reference.expr),
        syn::Expr::Path(path) => path_tail_ident(&path.path).as_deref() == Some("peer_name"),
        syn::Expr::Field(field) => {
            expr_references_peer_name(&field.base)
                || matches!(
                    &field.member,
                    syn::Member::Named(ident) if ident == "peer_name"
                )
        }
        // Peel the common wrapping forms so a projection fed `peer_name` through
        // a conversion chain (`peer_name.as_str().to_string()`,
        // `(&peer_name).clone()`, `peer_name.into()`) is still recognized — the
        // prior text-scan matched `peer_name` anywhere in the call argument.
        syn::Expr::MethodCall(call) => expr_references_peer_name(&call.receiver),
        syn::Expr::Paren(inner) => expr_references_peer_name(&inner.expr),
        syn::Expr::Group(inner) => expr_references_peer_name(&inner.expr),
        syn::Expr::Cast(cast) => expr_references_peer_name(&cast.expr),
        syn::Expr::Try(inner) => expr_references_peer_name(&inner.expr),
        syn::Expr::Await(inner) => expr_references_peer_name(&inner.base),
        _ => false,
    }
}

/// The last segment ident of a path, e.g. `a::b::peer_name` -> `peer_name`.
fn path_tail_ident(path: &syn::Path) -> Option<String> {
    path.segments.last().map(|seg| seg.ident.to_string())
}

/// `true` when the path's last two segments are exactly `outer::inner`
/// (e.g. `crate::foo::PeerConversationProjection::ResponseTerminal`).
fn path_tail_pair_is(path: &syn::Path, outer: &str, inner: &str) -> bool {
    let len = path.segments.len();
    if len < 2 {
        return false;
    }
    path.segments[len - 2].ident == outer && path.segments[len - 1].ident == inner
}

/// `true` when the path's trailing segments equal the `::`-joined `expected`
/// callee (e.g. `expected = "PeerResponseTerminalRouteIdentity::parse"` matches
/// `crate::a::PeerResponseTerminalRouteIdentity::parse`, and
/// `expected = "peer_response_terminal_input"` matches
/// `meerkat_runtime::peer_response_terminal_input`).
fn path_tail_matches(path: &syn::Path, expected: &str) -> bool {
    let expected_segments = expected.split("::").collect::<Vec<_>>();
    if path.segments.len() < expected_segments.len() {
        return false;
    }
    let skip = path.segments.len() - expected_segments.len();
    path.segments
        .iter()
        .skip(skip)
        .zip(expected_segments.iter())
        .all(|(seg, want)| seg.ident == *want)
}

fn collect_peer_response_terminal_core_fact_mismatches(
    rel: &str,
    source: &str,
    mismatches: &mut Vec<String>,
) -> Result<()> {
    let parsed = parse_production_file(source)
        .with_context(|| format!("parse peer-response terminal core fact owner {rel}"))?;

    let Some(source_struct) = find_struct_item(&parsed, "PeerResponseTerminalSource") else {
        mismatches.push(format!(
            "{rel}: PeerResponseTerminalSource is missing; terminal peer responses must remain distinct typed facts"
        ));
        return Ok(());
    };
    require_struct_field_type(
        rel,
        source_struct,
        "transport_identity",
        "Option<PeerResponseTerminalTransportIdentity>",
        |ty| type_is_option_of_named(ty, "PeerResponseTerminalTransportIdentity"),
        mismatches,
    );
    require_struct_field_type(
        rel,
        source_struct,
        "route_identity",
        "PeerResponseTerminalRouteIdentity",
        |ty| type_is_named(ty, "PeerResponseTerminalRouteIdentity"),
        mismatches,
    );
    require_struct_field_type(
        rel,
        source_struct,
        "display_identity",
        "PeerResponseTerminalDisplayIdentity",
        |ty| type_is_named(ty, "PeerResponseTerminalDisplayIdentity"),
        mismatches,
    );

    let Some(fact_struct) = find_struct_item(&parsed, "PeerResponseTerminalFact") else {
        mismatches.push(format!(
            "{rel}: PeerResponseTerminalFact is missing; terminal peer responses must remain distinct typed facts"
        ));
        return Ok(());
    };
    require_struct_field_type(
        rel,
        fact_struct,
        "source",
        "PeerResponseTerminalSource",
        |ty| type_is_named(ty, "PeerResponseTerminalSource"),
        mismatches,
    );
    require_struct_field_type(
        rel,
        fact_struct,
        "correlation_id",
        "PeerResponseTerminalCorrelationId",
        |ty| type_is_named(ty, "PeerResponseTerminalCorrelationId"),
        mismatches,
    );

    let Some(context_key_fn) = find_fn_item(&parsed, "peer_response_terminal_context_key") else {
        mismatches.push(format!(
            "{rel}: peer_response_terminal_context_key is missing; terminal context keys must be built from typed route/correlation facts"
        ));
        return Ok(());
    };
    require_context_key_signature(rel, context_key_fn, mismatches);

    Ok(())
}

fn find_struct_item<'a>(parsed: &'a syn::File, name: &str) -> Option<&'a syn::ItemStruct> {
    parsed.items.iter().find_map(|item| match item {
        syn::Item::Struct(item_struct) if item_struct.ident == name => Some(item_struct),
        _ => None,
    })
}

fn find_fn_item<'a>(parsed: &'a syn::File, name: &str) -> Option<&'a syn::ItemFn> {
    parsed.items.iter().find_map(|item| match item {
        syn::Item::Fn(item_fn) if item_fn.sig.ident == name => Some(item_fn),
        _ => None,
    })
}

fn require_struct_field_type(
    rel: &str,
    item_struct: &syn::ItemStruct,
    field_name: &str,
    expected: &str,
    matches_expected: impl Fn(&syn::Type) -> bool,
    mismatches: &mut Vec<String>,
) {
    let struct_name = item_struct.ident.to_string();
    let Some(field) = named_struct_field(item_struct, field_name) else {
        mismatches.push(format!(
            "{rel}: {struct_name}.{field_name} is missing; terminal peer-response facts must fail closed on typed identities"
        ));
        return;
    };

    if !matches_expected(&field.ty) {
        mismatches.push(format!(
            "{rel}:{}: {struct_name}.{field_name} must use {expected}, found `{}`; terminal peer-response facts must not fall back to a string identity bus",
            field.ident
                .as_ref()
                .map(|ident| ident.span().start().line)
                .unwrap_or(1),
            rust_type_tokens(&field.ty)
        ));
    }
}

fn named_struct_field<'a>(
    item_struct: &'a syn::ItemStruct,
    field_name: &str,
) -> Option<&'a syn::Field> {
    let syn::Fields::Named(fields) = &item_struct.fields else {
        return None;
    };
    fields.named.iter().find(|field| {
        field
            .ident
            .as_ref()
            .is_some_and(|ident| ident == field_name)
    })
}

fn require_context_key_signature(rel: &str, item_fn: &syn::ItemFn, mismatches: &mut Vec<String>) {
    let typed_inputs = item_fn
        .sig
        .inputs
        .iter()
        .filter_map(|arg| match arg {
            syn::FnArg::Typed(pat_type) => Some(pat_type),
            syn::FnArg::Receiver(_) => None,
        })
        .collect::<Vec<_>>();

    if typed_inputs.len() != 2 {
        mismatches.push(format!(
            "{rel}:{}: peer_response_terminal_context_key must take typed route/correlation facts, found {} parameter(s)",
            item_fn.sig.ident.span().start().line,
            typed_inputs.len()
        ));
        return;
    }

    if !type_is_ref_to_named(&typed_inputs[0].ty, "PeerResponseTerminalRouteIdentity") {
        mismatches.push(format!(
            "{rel}:{}: peer_response_terminal_context_key route_identity parameter must use &PeerResponseTerminalRouteIdentity, found `{}`",
            typed_inputs[0].pat.span().start().line,
            rust_type_tokens(&typed_inputs[0].ty)
        ));
    }
    if !type_is_named(&typed_inputs[1].ty, "PeerResponseTerminalCorrelationId") {
        mismatches.push(format!(
            "{rel}:{}: peer_response_terminal_context_key correlation_id parameter must use PeerResponseTerminalCorrelationId, found `{}`",
            typed_inputs[1].pat.span().start().line,
            rust_type_tokens(&typed_inputs[1].ty)
        ));
    }
}

fn type_is_ref_to_named(ty: &syn::Type, expected: &str) -> bool {
    matches!(ty, syn::Type::Reference(reference) if type_is_named(&reference.elem, expected))
}

fn type_is_option_of_named(ty: &syn::Type, expected_inner: &str) -> bool {
    let syn::Type::Path(type_path) = ty else {
        return false;
    };
    let Some(segment) = type_path.path.segments.last() else {
        return false;
    };
    if segment.ident != "Option" {
        return false;
    }
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return false;
    };
    let mut args = args.args.iter();
    let Some(syn::GenericArgument::Type(inner)) = args.next() else {
        return false;
    };
    args.next().is_none() && type_is_named(inner, expected_inner)
}

fn type_is_named(ty: &syn::Type, expected: &str) -> bool {
    let syn::Type::Path(type_path) = ty else {
        return false;
    };
    type_path
        .path
        .segments
        .last()
        .is_some_and(|segment| segment.ident == expected && segment.arguments.is_empty())
}

fn rust_type_tokens(ty: &syn::Type) -> String {
    ty.to_token_stream()
        .to_string()
        .replace(" :: ", "::")
        .replace(" < ", "<")
        .replace(" >", ">")
        .replace(" , ", ", ")
}

pub fn collect_direct_flow_reducer_transition_mismatches(root: &Path) -> Result<Vec<String>> {
    let mut mismatches = Vec::new();
    let forbidden_modules = ["flow_run", "flow_frame", "loop_iteration"];
    let forbidden_flow_projection_fields = [
        "phase",
        "step_status",
        "output_recorded",
        "step_condition_results",
        "target_counts",
        "target_success_counts",
        "target_terminal_failure_counts",
        "target_retry_counts",
        "failure_count",
        "consecutive_failure_count",
        "ready_frames",
        "ready_frame_membership",
        "pending_body_frame_loops",
        "pending_body_frame_loop_membership",
        "active_node_count",
        "active_frame_count",
        "last_granted_frame",
        "last_granted_loop",
        "max_active_nodes",
        "max_active_frames",
        "max_frame_depth",
    ];
    let forbidden_frame_projection_fields = [
        "phase",
        "last_admitted_node",
        "node_status",
        "ready_queue",
        "output_recorded",
        "node_condition_results",
    ];
    // Forbidden projection CAS-writer *method names* — resolved structurally
    // (method-call / UFCS callee idents in the AST), never as line-text
    // substrings, so comments/strings cannot false-positive and a call split
    // across lines is still caught.
    let forbidden_projection_cas_writes = [
        "cas_flow_state",
        "cas_run_snapshot",
        "cas_frame_state",
        "cas_complete_step_and_record_output",
        "cas_loop_state",
        "cas_grant_node_slot",
        "cas_start_loop",
        "cas_grant_body_frame_start",
        "cas_complete_body_frame",
        "cas_loop_request_body_frame",
        "cas_complete_loop",
    ];

    for path in production_rust_source_paths(root)? {
        let rel = relative_slash_path(root, &path)?;
        // Whole-file test fixtures (`.../tests.rs`) are out of scope for this
        // production gate (path-name membership, not a source scan). Inline
        // `#[cfg(test)]` items are dropped structurally by
        // `parse_production_file` before the walk, which also closes the old
        // line-counting hole where code *after* a closed inline test module
        // was treated as test-only.
        if rel.ends_with("/tests.rs") {
            continue;
        }
        let contents = fs::read_to_string(&path).with_context(|| {
            format!("read flow reducer transition candidate {}", path.display())
        })?;

        // The transition-call, reducer-`Input`-construction,
        // projection-field-write, and CAS store-write detections are
        // AST-derived: the visitor matches the banned *semantic shape* (a
        // call whose callee path resolves to `module::transition`, an
        // enum-variant path under `module::Input`, a place-expression
        // assignment / mutating method call into `.flow_state.<field>` /
        // `.kernel_state.<field>`, a method/UFCS call whose callee ident is a
        // forbidden `cas_*` projection writer) rather than a substring of the
        // raw line. A token rename that keeps the banned relationship still
        // fails, a banned token in a comment/string no longer
        // false-positives, and a write split across lines is still caught.
        // Import aliases (`use module as alias`, `use module::{...}`, glob)
        // are resolved structurally from the `use` AST. `#[cfg(test)]` items
        // are dropped structurally before the walk, mirroring the
        // peer-response-terminal AST visitors.
        if let Ok(parsed) = parse_production_file(&contents) {
            let aliases = collect_flow_reducer_use_aliases(&parsed, forbidden_modules);
            let mut visitor = FlowReducerTransitionVisitor::new(
                &aliases,
                &forbidden_flow_projection_fields,
                &forbidden_frame_projection_fields,
                &forbidden_projection_cas_writes,
            );
            visitor.visit_file(&parsed);
            for hit in visitor.hits {
                let allowed = match &hit.kind {
                    FlowReducerHitKind::Transition { module }
                    | FlowReducerHitKind::Input { module } => {
                        flow_reducer_direct_use_is_structurally_allowed(&rel, module, &hit)
                    }
                    FlowReducerHitKind::ProjectionWrite => false,
                    FlowReducerHitKind::CasStoreWrite => {
                        flow_reducer_projection_commit_is_structurally_allowed(&rel, &hit)
                    }
                };
                if allowed {
                    continue;
                }
                mismatches.push(format!("{}: {rel}:{}", hit.message, hit.line));
            }
        }
    }

    Ok(mismatches)
}

/// Resolved import aliases for the forbidden flow-reducer modules in one file.
///
/// Built structurally from the `use` AST (not a line text-scan) so a banned
/// reducer reached through `use module as alias`, `use module::transition as x`,
/// `use module::{Input as Y}`, or `use module::*` is recognized regardless of
/// formatting or how the import is wrapped.
struct FlowReducerUseAliases {
    /// alias path-head segment -> canonical module (e.g. `fr` -> `flow_run`,
    /// and each `module` -> itself so unaliased `module::transition` resolves).
    module_aliases: BTreeMap<String, String>,
    /// bare imported `transition` (possibly renamed) -> canonical module.
    transition_aliases: BTreeMap<String, String>,
    /// bare imported `Input` (possibly renamed) -> canonical module.
    input_aliases: BTreeMap<String, String>,
}

fn collect_flow_reducer_use_aliases(
    file: &syn::File,
    forbidden_modules: [&str; 3],
) -> FlowReducerUseAliases {
    let mut module_aliases = BTreeMap::new();
    let mut transition_aliases = BTreeMap::new();
    let mut input_aliases = BTreeMap::new();
    for module in forbidden_modules {
        module_aliases.insert(module.to_string(), module.to_string());
    }
    let mut visitor = FlowReducerUseVisitor {
        forbidden_modules,
        module_aliases: &mut module_aliases,
        transition_aliases: &mut transition_aliases,
        input_aliases: &mut input_aliases,
    };
    visitor.visit_file(file);
    FlowReducerUseAliases {
        module_aliases,
        transition_aliases,
        input_aliases,
    }
}

struct FlowReducerUseVisitor<'a> {
    forbidden_modules: [&'a str; 3],
    module_aliases: &'a mut BTreeMap<String, String>,
    transition_aliases: &'a mut BTreeMap<String, String>,
    input_aliases: &'a mut BTreeMap<String, String>,
}

impl FlowReducerUseVisitor<'_> {
    /// Walk a `use` tree, tracking the trailing path segment of the module
    /// currently in scope. When a forbidden module segment is reached, descend
    /// to classify the imported leaf (`transition` / `Input` / glob / rename /
    /// `as` on the module itself).
    fn walk_tree(&mut self, tree: &syn::UseTree, parent_segment: Option<&str>) {
        match tree {
            syn::UseTree::Path(path) => {
                let segment = path.ident.to_string();
                self.walk_tree(&path.tree, Some(&segment));
            }
            syn::UseTree::Name(name) => {
                // `use a::b::flow_run;` — `flow_run` brings the module into
                // scope under its own name, or as the leaf of a forbidden
                // module path. Either way `module::...` keeps resolving.
                let ident = name.ident.to_string();
                if let Some(module) = self.forbidden_module_for(&ident) {
                    self.module_aliases.insert(ident, module);
                } else if let Some(module) =
                    parent_segment.and_then(|p| self.forbidden_module_for(p))
                {
                    // `use module::transition;` / `use module::Input;`.
                    self.classify_leaf(&ident, None, &module);
                }
            }
            syn::UseTree::Rename(rename) => {
                let ident = rename.ident.to_string();
                let alias = rename.rename.to_string();
                if let Some(module) = self.forbidden_module_for(&ident) {
                    // `use a::b::flow_run as fr;`
                    self.module_aliases.insert(alias, module);
                } else if let Some(module) =
                    parent_segment.and_then(|p| self.forbidden_module_for(p))
                {
                    // `use module::transition as run_transition;`
                    self.classify_leaf(&ident, Some(&alias), &module);
                }
            }
            syn::UseTree::Glob(_) => {
                if let Some(module) = parent_segment.and_then(|p| self.forbidden_module_for(p)) {
                    // `use module::*;` brings both `transition` and `Input`
                    // into scope under their canonical names.
                    self.transition_aliases
                        .insert("transition".to_string(), module.clone());
                    self.input_aliases.insert("Input".to_string(), module);
                }
            }
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.walk_tree(item, parent_segment);
                }
            }
        }
    }

    fn forbidden_module_for(&self, ident: &str) -> Option<String> {
        self.forbidden_modules
            .iter()
            .find(|module| **module == ident)
            .map(|module| module.to_string())
    }

    fn classify_leaf(&mut self, leaf: &str, alias: Option<&str>, module: &str) {
        match leaf {
            "transition" => {
                let name = alias.unwrap_or("transition").to_string();
                self.transition_aliases.insert(name, module.to_string());
            }
            "Input" => {
                let name = alias.unwrap_or("Input").to_string();
                self.input_aliases.insert(name, module.to_string());
            }
            _ => {}
        }
    }
}

impl<'ast> Visit<'ast> for FlowReducerUseVisitor<'_> {
    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        self.walk_tree(&node.tree, None);
        syn::visit::visit_item_use(self, node);
    }
}

/// What kind of banned flow-reducer relationship a visitor hit represents.
enum FlowReducerHitKind {
    Transition {
        module: String,
    },
    Input {
        module: String,
    },
    ProjectionWrite,
    /// A CAS store-write call (`.cas_flow_state(..)` and friends) — detected
    /// structurally as a method call / UFCS call whose callee name is one of
    /// the forbidden projection CAS writers, not as a line-text substring.
    CasStoreWrite,
}

/// One AST-detected banned flow-reducer use, carrying the already-rendered
/// message prefix (line/path appended by the caller so the report shape
/// matches the prior text scanner exactly) plus the structural allow-list
/// context for the hit kind.
struct FlowReducerHit {
    line: usize,
    kind: FlowReducerHitKind,
    message: String,
    /// Structural context for the CAS-write allow decision (K22(c)): the
    /// allow-list keys off AST facts captured at the hit (enclosing function,
    /// signature types, preceding callees, call-argument idents, enclosing
    /// match-arm patterns) instead of line-text windows.
    cas_allow: Option<CasWriteAllowContext>,
    /// Structural context for the direct Transition/Input allow decision in
    /// the `run.rs` reducer-owned wrappers — same AST-fact discipline as
    /// `cas_allow`, never line-text windows.
    direct_allow: Option<DirectUseAllowContext>,
}

/// AST-derived context for one direct reducer Transition/Input hit, used by
/// `flow_reducer_direct_use_is_structurally_allowed`. Every field is
/// resolved structurally (syn visitors) — never as raw-line substrings or
/// compacted-signature text — so comments/strings cannot false-allow and a
/// signature or `authority.require(..)` call split across lines is still
/// classified correctly.
#[derive(Default, Clone)]
struct DirectUseAllowContext {
    /// Name of the enclosing production function, if any.
    enclosing_fn: Option<String>,
    /// Rendered `MobMachineFlowAuthorityKind::<Variant>` tail-pairs passed to
    /// an `authority.require(..)` call earlier (in source order) in the
    /// enclosing function body.
    preceding_authority_require_kinds: BTreeSet<String>,
    /// Path-segment idents of the enclosing `impl` block's self type.
    enclosing_impl_type_idents: BTreeSet<String>,
    /// Path segments of the enclosing function's structural return type
    /// (`-> flow_run::Input` yields `["flow_run", "Input"]`).
    fn_return_type_segments: Vec<String>,
}

/// AST-derived context for one forbidden `cas_*` projection-write hit, used
/// by `flow_reducer_projection_commit_is_structurally_allowed`. Every field
/// is resolved structurally (syn visitors) — never as raw-line substrings —
/// so comments/strings cannot false-positive and calls split across lines
/// are still classified correctly.
#[derive(Default, Clone)]
struct CasWriteAllowContext {
    /// Callee name of the CAS write (e.g. `cas_flow_state`).
    cas_method: String,
    /// Name of the enclosing production function, if any.
    enclosing_fn: Option<String>,
    /// Path-segment idents appearing in the enclosing function signature.
    signature_type_idents: BTreeSet<String>,
    /// Callee idents (method calls / call-path tails) visited earlier in the
    /// enclosing function body, in source order, before this CAS write.
    preceding_callee_idents: BTreeSet<String>,
    /// Path-segment idents of expression paths visited earlier in the
    /// enclosing function body before this CAS write (catches
    /// `MobMachineFlowRunCommand::Variant` command sources).
    preceding_path_idents: BTreeSet<String>,
    /// Idents (path segments + named field members) inside this CAS call's
    /// argument expressions.
    call_arg_idents: BTreeSet<String>,
    /// Rendered `Path::Segments` of every enclosing `match`-arm pattern.
    enclosing_match_arm_patterns: Vec<String>,
    /// Whole-function fact: the enclosing function commits prepared DSL
    /// inputs via `commit_prepared_dsl_input(prepared)`.
    fn_commits_prepared_inputs: bool,
    /// Whole-function fact: the enclosing function prepares machine inputs
    /// via `prepare_dsl_inputs(plan.machine_inputs(), ..)`.
    fn_prepares_machine_inputs: bool,
}

/// Per-function tracking state for the flow-reducer visitor: facts needed by
/// the structural CAS allow-list, accumulated in source order while walking
/// the function body.
#[derive(Default)]
struct FlowReducerFnContext {
    name: String,
    signature_type_idents: BTreeSet<String>,
    callee_idents: BTreeSet<String>,
    path_idents: BTreeSet<String>,
    commits_prepared_inputs: bool,
    prepares_machine_inputs: bool,
    /// `MobMachineFlowAuthorityKind::<Variant>` tail-pairs passed to an
    /// `authority.require(..)` call seen so far (in source order) in this
    /// function body — structural input to the direct-use allow-list.
    authority_require_kinds: BTreeSet<String>,
    /// Path segments of this function's structural return type, if any.
    return_type_segments: Vec<String>,
    /// Indices into `hits` for CAS hits inside this function; whole-function
    /// facts are backfilled when the function walk completes.
    cas_hit_indices: Vec<usize>,
}

/// Collect every path-segment ident under a syntax node.
struct PathIdentCollector<'a> {
    idents: &'a mut BTreeSet<String>,
}

impl<'ast> Visit<'ast> for PathIdentCollector<'_> {
    fn visit_path_segment(&mut self, node: &'ast syn::PathSegment) {
        self.idents.insert(node.ident.to_string());
        syn::visit::visit_path_segment(self, node);
    }
}

/// Collect path-segment idents and named field-member idents inside an
/// expression (used for CAS call arguments, so `outcome.next_state` and a
/// bare `next_state` binding both resolve to `next_state`).
struct ExprIdentCollector<'a> {
    idents: &'a mut BTreeSet<String>,
}

impl<'ast> Visit<'ast> for ExprIdentCollector<'_> {
    fn visit_path_segment(&mut self, node: &'ast syn::PathSegment) {
        self.idents.insert(node.ident.to_string());
        syn::visit::visit_path_segment(self, node);
    }

    fn visit_member(&mut self, node: &'ast syn::Member) {
        if let syn::Member::Named(ident) = node {
            self.idents.insert(ident.to_string());
        }
        syn::visit::visit_member(self, node);
    }
}

/// Collect rendered paths from a match-arm pattern
/// (`FlowFrameLoopStorePlan::RunStateOnly { .. }` -> "FlowFrameLoopStorePlan::RunStateOnly").
struct PatternPathCollector<'a> {
    paths: &'a mut Vec<String>,
}

impl<'ast> Visit<'ast> for PatternPathCollector<'_> {
    fn visit_path(&mut self, node: &'ast syn::Path) {
        let rendered = node
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>()
            .join("::");
        self.paths.push(rendered);
        syn::visit::visit_path(self, node);
    }
}

/// True when an expression contains a `plan.machine_inputs()` method call.
struct MachineInputsOnPlanFinder {
    found: bool,
}

impl<'ast> Visit<'ast> for MachineInputsOnPlanFinder {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if node.method == "machine_inputs"
            && matches!(node.receiver.as_ref(), syn::Expr::Path(path) if path.path.is_ident("plan"))
        {
            self.found = true;
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

/// AST visitor matching the banned flow-reducer shapes: a transition call, a
/// reducer `Input` enum-variant construction, and a direct projection-field
/// write. Detection is structural so a token rename that keeps the banned
/// relationship still fails.
struct FlowReducerTransitionVisitor<'a> {
    aliases: &'a FlowReducerUseAliases,
    flow_fields: &'a [&'a str],
    frame_fields: &'a [&'a str],
    cas_write_methods: &'a [&'a str],
    hits: Vec<FlowReducerHit>,
    /// Enclosing-function context stack (innermost last) for the structural
    /// CAS allow-list.
    fn_stack: Vec<FlowReducerFnContext>,
    /// Enclosing `match`-arm pattern paths (innermost last).
    arm_patterns: Vec<String>,
    /// Path-segment idents of enclosing `impl` self types (innermost last)
    /// for the structural direct-use allow-list.
    impl_type_stack: Vec<BTreeSet<String>>,
}

impl<'a> FlowReducerTransitionVisitor<'a> {
    fn new(
        aliases: &'a FlowReducerUseAliases,
        flow_fields: &'a [&'a str],
        frame_fields: &'a [&'a str],
        cas_write_methods: &'a [&'a str],
    ) -> Self {
        Self {
            aliases,
            flow_fields,
            frame_fields,
            cas_write_methods,
            hits: Vec::new(),
            fn_stack: Vec::new(),
            arm_patterns: Vec::new(),
            impl_type_stack: Vec::new(),
        }
    }

    fn enter_fn(&mut self, sig: &syn::Signature) {
        let mut signature_type_idents = BTreeSet::new();
        PathIdentCollector {
            idents: &mut signature_type_idents,
        }
        .visit_signature(sig);
        let return_type_segments = match &sig.output {
            syn::ReturnType::Type(_, ty) => structural_type_path_segments(ty),
            syn::ReturnType::Default => Vec::new(),
        };
        self.fn_stack.push(FlowReducerFnContext {
            name: sig.ident.to_string(),
            signature_type_idents,
            return_type_segments,
            ..FlowReducerFnContext::default()
        });
    }

    fn exit_fn(&mut self) {
        if let Some(context) = self.fn_stack.pop() {
            for index in context.cas_hit_indices {
                if let Some(allow) = self
                    .hits
                    .get_mut(index)
                    .and_then(|hit| hit.cas_allow.as_mut())
                {
                    allow.fn_commits_prepared_inputs = context.commits_prepared_inputs;
                    allow.fn_prepares_machine_inputs = context.prepares_machine_inputs;
                }
            }
        }
    }

    /// Record whole-function preparation/commit facts and the source-ordered
    /// callee set for a call with the given callee ident and arguments.
    fn record_callee<'e>(
        &mut self,
        callee: &str,
        args: impl Iterator<Item = &'e syn::Expr> + Clone,
    ) {
        let Some(context) = self.fn_stack.last_mut() else {
            return;
        };
        context.callee_idents.insert(callee.to_string());
        if callee == "commit_prepared_dsl_input"
            && args
                .clone()
                .any(|arg| matches!(arg, syn::Expr::Path(path) if path.path.is_ident("prepared")))
        {
            context.commits_prepared_inputs = true;
        }
        if callee == "prepare_dsl_inputs" {
            let mut finder = MachineInputsOnPlanFinder { found: false };
            for arg in args {
                finder.visit_expr(arg);
            }
            if finder.found {
                context.prepares_machine_inputs = true;
            }
        }
    }

    /// Build the structural allow context for one CAS hit from the current
    /// visitor position.
    fn cas_allow_context<'e>(
        &self,
        method: &str,
        args: impl Iterator<Item = &'e syn::Expr>,
    ) -> CasWriteAllowContext {
        let mut call_arg_idents = BTreeSet::new();
        for arg in args {
            ExprIdentCollector {
                idents: &mut call_arg_idents,
            }
            .visit_expr(arg);
        }
        let fn_context = self.fn_stack.last();
        CasWriteAllowContext {
            cas_method: method.to_string(),
            enclosing_fn: fn_context.map(|context| context.name.clone()),
            signature_type_idents: fn_context
                .map(|context| context.signature_type_idents.clone())
                .unwrap_or_default(),
            preceding_callee_idents: fn_context
                .map(|context| context.callee_idents.clone())
                .unwrap_or_default(),
            preceding_path_idents: fn_context
                .map(|context| context.path_idents.clone())
                .unwrap_or_default(),
            call_arg_idents,
            enclosing_match_arm_patterns: self.arm_patterns.clone(),
            fn_commits_prepared_inputs: false,
            fn_prepares_machine_inputs: false,
        }
    }

    /// Build the structural allow context for one direct Transition/Input
    /// hit from the current visitor position.
    fn direct_use_allow_context(&self) -> DirectUseAllowContext {
        let fn_context = self.fn_stack.last();
        DirectUseAllowContext {
            enclosing_fn: fn_context.map(|context| context.name.clone()),
            preceding_authority_require_kinds: fn_context
                .map(|context| context.authority_require_kinds.clone())
                .unwrap_or_default(),
            enclosing_impl_type_idents: self.impl_type_stack.last().cloned().unwrap_or_default(),
            fn_return_type_segments: fn_context
                .map(|context| context.return_type_segments.clone())
                .unwrap_or_default(),
        }
    }

    /// Classify a callee path as a reducer `transition` call.
    ///
    /// Two shapes resolve: a module-qualified call `alias::transition(...)`
    /// (head segment is a forbidden module / module-alias and the tail is
    /// `transition`), and a bare imported transition alias `frame_transition(...)`.
    fn transition_call_for(&self, path: &syn::Path) -> Option<(String, String)> {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segments.len() >= 2 && segments[segments.len() - 1] == "transition" {
            let head = &segments[0];
            if let Some(module) = self.aliases.module_aliases.get(head) {
                return Some((module.clone(), format!("{head}::transition(")));
            }
        }
        if segments.len() == 1
            && let Some(module) = self.aliases.transition_aliases.get(&segments[0])
        {
            return Some((module.clone(), segments[0].clone()));
        }
        None
    }

    /// Classify a path as a reducer `Input` enum-variant construction.
    ///
    /// Resolves `alias::Input::Variant` (module-qualified) and `FrameInput::Variant`
    /// / `Input::Variant` (bare imported input alias).
    fn input_path_for(&self, path: &syn::Path) -> Option<(String, String)> {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        // module-qualified: `..::module::Input::Variant`
        for (idx, segment) in segments.iter().enumerate() {
            if segment == "Input"
                && idx >= 1
                && idx + 1 < segments.len()
                && let Some(module) = self.aliases.module_aliases.get(&segments[idx - 1])
            {
                return Some((module.clone(), format!("{}::Input::", segments[idx - 1])));
            }
        }
        // bare imported input alias: `<alias>::Variant`
        if segments.len() >= 2
            && let Some(module) = self.aliases.input_aliases.get(&segments[0])
        {
            return Some((module.clone(), segments[0].clone()));
        }
        None
    }

    fn push_transition(&mut self, span: proc_macro2::Span, module: String, display: String) {
        let direct_allow = Some(self.direct_use_allow_context());
        self.hits.push(FlowReducerHit {
            line: span.start().line,
            kind: FlowReducerHitKind::Transition { module },
            message: format!(
                "direct live-flow reducer transition `{display}` is not MobMachine-command gated"
            ),
            cas_allow: None,
            direct_allow,
        });
    }

    fn push_transition_alias(&mut self, span: proc_macro2::Span, module: String, alias: String) {
        let direct_allow = Some(self.direct_use_allow_context());
        self.hits.push(FlowReducerHit {
            line: span.start().line,
            kind: FlowReducerHitKind::Transition { module },
            message: format!(
                "direct live-flow reducer transition alias `{alias}` is not MobMachine-command gated"
            ),
            cas_allow: None,
            direct_allow,
        });
    }

    fn push_input(&mut self, span: proc_macro2::Span, module: String, alias: String) {
        let direct_allow = Some(self.direct_use_allow_context());
        self.hits.push(FlowReducerHit {
            line: span.start().line,
            kind: FlowReducerHitKind::Input { module },
            message: format!(
                "direct live-flow reducer input alias `{alias}` is not MobMachine-command gated"
            ),
            cas_allow: None,
            direct_allow,
        });
    }

    /// Record a reducer `Input` enum-variant construction from a path
    /// reference. Transition *calls* are detected at the call site
    /// (`visit_expr_call`) to carry the `alias::transition(` token shape; bare
    /// transition-alias references that are not calls are not reducer
    /// transitions, so they are intentionally not reported here.
    fn record_input_path(&mut self, path: &syn::Path) {
        if let Some((module, alias)) = self.input_path_for(path) {
            self.push_input(path.span(), module, alias);
        }
    }

    /// The forbidden projection field touched by a place expression, if any.
    /// Matches `<recv>.flow_state.<field>` and `<recv>.kernel_state.<field>`
    /// across the AST (so a multi-line place expression is still caught).
    fn projection_field_token(&self, expr: &syn::Expr) -> Option<String> {
        let syn::Expr::Field(outer) = expr else {
            return None;
        };
        let syn::Member::Named(field_ident) = &outer.member else {
            return None;
        };
        let field = field_ident.to_string();
        let syn::Expr::Field(base) = outer.base.as_ref() else {
            return None;
        };
        let syn::Member::Named(base_ident) = &base.member else {
            return None;
        };
        let base_name = base_ident.to_string();
        if base_name == "flow_state" && self.flow_fields.contains(&field.as_str()) {
            return Some(format!(".flow_state.{field}"));
        }
        if base_name == "kernel_state" && self.frame_fields.contains(&field.as_str()) {
            return Some(format!(".kernel_state.{field}"));
        }
        None
    }

    fn push_projection_write(&mut self, span: proc_macro2::Span, token: String) {
        self.hits.push(FlowReducerHit {
            line: span.start().line,
            kind: FlowReducerHitKind::ProjectionWrite,
            message: format!(
                "direct live-flow projection mutation `{token}` is not MobMachine-command gated"
            ),
            cas_allow: None,
            direct_allow: None,
        });
    }

    fn push_cas_store_write(
        &mut self,
        span: proc_macro2::Span,
        method: &str,
        cas_allow: CasWriteAllowContext,
    ) {
        // Keep the `.method(` token shape so the report matches the prior
        // text scanner exactly.
        let token = format!(".{method}(");
        let hit_index = self.hits.len();
        self.hits.push(FlowReducerHit {
            line: span.start().line,
            kind: FlowReducerHitKind::CasStoreWrite,
            message: format!(
                "direct live-flow projection mutation `{token}` is not MobMachine-command gated"
            ),
            cas_allow: Some(cas_allow),
            direct_allow: None,
        });
        if let Some(context) = self.fn_stack.last_mut() {
            context.cas_hit_indices.push(hit_index);
        }
    }

    /// `true` for a method that mutates the receiver in place (the set the
    /// prior `projection_field_is_directly_written` text scanner recognized).
    fn is_mutating_method(name: &str) -> bool {
        matches!(name, "insert" | "remove" | "clear" | "push" | "retain")
    }
}

impl<'ast> Visit<'ast> for FlowReducerTransitionVisitor<'_> {
    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.enter_fn(&node.sig);
        syn::visit::visit_item_fn(self, node);
        self.exit_fn();
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.enter_fn(&node.sig);
        syn::visit::visit_impl_item_fn(self, node);
        self.exit_fn();
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let mut idents = BTreeSet::new();
        PathIdentCollector {
            idents: &mut idents,
        }
        .visit_type(node.self_ty.as_ref());
        self.impl_type_stack.push(idents);
        syn::visit::visit_item_impl(self, node);
        self.impl_type_stack.pop();
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        let depth = self.arm_patterns.len();
        let mut paths = Vec::new();
        PatternPathCollector { paths: &mut paths }.visit_pat(&node.pat);
        self.arm_patterns.extend(paths);
        syn::visit::visit_arm(self, node);
        self.arm_patterns.truncate(depth);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref() {
            if let Some(last) = path.path.segments.last() {
                self.record_callee(&last.ident.to_string(), node.args.iter());
            }
            if let Some((module, display)) = self.transition_call_for(&path.path) {
                if display.ends_with("::transition(") {
                    self.push_transition(node.span(), module, display);
                } else {
                    self.push_transition_alias(node.span(), module, display);
                }
            }
            // UFCS form of a CAS store write (`Store::cas_flow_state(&store, ..)`)
            // is the same banned semantic shape as the method-call form.
            if let Some(last) = path.path.segments.last() {
                let name = last.ident.to_string();
                if self.cas_write_methods.contains(&name.as_str()) {
                    let cas_allow = self.cas_allow_context(&name, node.args.iter());
                    self.push_cas_store_write(last.ident.span(), &name, cas_allow);
                }
            }
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        self.record_input_path(&node.path);
        if let Some(context) = self.fn_stack.last_mut() {
            for segment in &node.path.segments {
                context.path_idents.insert(segment.ident.to_string());
            }
        }
        syn::visit::visit_expr_path(self, node);
    }

    fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
        if let Some(token) = self.projection_field_token(&node.left) {
            self.push_projection_write(node.span(), token);
        }
        syn::visit::visit_expr_assign(self, node);
    }

    fn visit_expr_binary(&mut self, node: &'ast syn::ExprBinary) {
        // Compound assignment (`+=` / `-=`) parses as a binary op whose left is
        // the place expression; the prior text scanner banned these too.
        if matches!(node.op, syn::BinOp::AddAssign(_) | syn::BinOp::SubAssign(_))
            && let Some(token) = self.projection_field_token(&node.left)
        {
            self.push_projection_write(node.span(), token);
        }
        syn::visit::visit_expr_binary(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        if Self::is_mutating_method(&node.method.to_string())
            && let Some(token) = self.projection_field_token(&node.receiver)
        {
            self.push_projection_write(node.span(), token);
        }
        let method = node.method.to_string();
        self.record_callee(&method, node.args.iter());
        // `authority.require(MobMachineFlowAuthorityKind::..)` is the
        // structural authority fact the direct-use allow-list keys on:
        // resolve the kind from the argument path AST, never from line text.
        if method == "require"
            && matches!(node.receiver.as_ref(), syn::Expr::Path(path) if path.path.is_ident("authority"))
            && let Some(context) = self.fn_stack.last_mut()
        {
            for arg in &node.args {
                collect_flow_authority_kind_pairs(arg, &mut context.authority_require_kinds);
            }
        }
        if self.cas_write_methods.contains(&method.as_str()) {
            let cas_allow = self.cas_allow_context(&method, node.args.iter());
            self.push_cas_store_write(node.method.span(), &method, cas_allow);
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

/// Collect rendered `MobMachineFlowAuthorityKind::<Variant>` tail-pairs from
/// every path inside the expression subtree.
fn collect_flow_authority_kind_pairs(expr: &syn::Expr, kinds: &mut BTreeSet<String>) {
    struct KindPairCollector<'a> {
        kinds: &'a mut BTreeSet<String>,
    }
    impl<'ast> Visit<'ast> for KindPairCollector<'_> {
        fn visit_path(&mut self, node: &'ast syn::Path) {
            let segments: Vec<String> = node.segments.iter().map(|s| s.ident.to_string()).collect();
            for window in segments.windows(2) {
                if window[0] == "MobMachineFlowAuthorityKind" {
                    self.kinds
                        .insert(format!("MobMachineFlowAuthorityKind::{}", window[1]));
                }
            }
            syn::visit::visit_path(self, node);
        }
    }
    KindPairCollector { kinds }.visit_expr(expr);
}

/// Path segments of a structural type, unwrapping references/parens/groups
/// (`-> &flow_run::Input` yields `["flow_run", "Input"]`).
fn structural_type_path_segments(ty: &syn::Type) -> Vec<String> {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect(),
        syn::Type::Reference(reference) => structural_type_path_segments(&reference.elem),
        syn::Type::Paren(paren) => structural_type_path_segments(&paren.elem),
        syn::Type::Group(group) => structural_type_path_segments(&group.elem),
        _ => Vec::new(),
    }
}

pub fn collect_mob_runtime_catalog_command_gate_mismatches(root: &Path) -> Result<Vec<String>> {
    let actor_path = root.join("crates/meerkat-mob/src/runtime/actor.rs");
    if !actor_path.exists() {
        return Ok(Vec::new());
    }

    let contents = fs::read_to_string(&actor_path)
        .with_context(|| format!("read Mob runtime actor {}", actor_path.display()))?;
    let rel = relative_slash_path(root, &actor_path)?;
    let parsed = parse_production_file(&contents)
        .map_err(|error| anyhow!("parse Mob runtime actor {}: {error}", actor_path.display()))?;
    let critical_inputs = [
        MobCatalogCommandGateSpec {
            input: "RunFlow",
            scope: MobCatalogCommandGateScope::Function("handle_run_flow"),
        },
        MobCatalogCommandGateSpec {
            input: "CancelFlow",
            scope: MobCatalogCommandGateScope::Function("handle_cancel_flow"),
        },
        MobCatalogCommandGateSpec {
            input: "SetSpawnPolicy",
            scope: MobCatalogCommandGateScope::CommandArm("SetSpawnPolicy"),
        },
        MobCatalogCommandGateSpec {
            input: "ForceCancel",
            scope: MobCatalogCommandGateScope::Function("handle_force_cancel"),
        },
    ];
    let mut mismatches = Vec::new();

    for spec in critical_inputs {
        if !mob_catalog_command_gate_is_fail_closed(&parsed, spec) {
            mismatches.push(format!(
                "MobCommand::{} is catalog-classified but does not fail-close on MobMachineInput::{} in {}",
                spec.input, spec.input, rel
            ));
        }
    }

    Ok(mismatches)
}

#[derive(Debug, Clone, Copy)]
struct MobCatalogCommandGateSpec {
    input: &'static str,
    scope: MobCatalogCommandGateScope,
}

#[derive(Debug, Clone, Copy)]
enum MobCatalogCommandGateScope {
    Function(&'static str),
    CommandArm(&'static str),
}

/// MobMachine admission seams whose successful, propagated result proves the
/// shell consulted machine authority before mutating shell state.
const MOB_CATALOG_GATE_METHODS: [&str; 5] = [
    "probe_mob_machine_input",
    "apply_dsl_input",
    "prepare_dsl_input",
    "apply_command_admission",
    "prepare_command_admission",
];

/// AST-level fail-closed audit for one catalog-classified Mob command.
///
/// The prior implementation located the scope by compacted-text needle +
/// brace counting and classified fail-closed handling by joining a ±N line
/// window into a token string (`compact.contains("apply_dsl_input(")` &&
/// `compact.contains('?')`). That recognized banned/required *relationships*
/// only as substrings: a `?` anywhere in the window (e.g. inside an
/// unrelated call or a string literal) satisfied the gate, and a rename or
/// reformat could silently change what the window saw.
///
/// This version resolves the scope structurally (named fn item / `match` arm
/// whose pattern is `MobCommand::<variant>`) and classifies the gate on AST
/// shape: a gate-seam call (one of [`MOB_CATALOG_GATE_METHODS`]) that
/// *carries the input variant* must have its `Result` propagated — wrapped
/// in `?` (`syn::Expr::Try`) or mapped through `.map_err(..)` — or be the
/// probe seam, which is fail-closed by construction. A discarded result
/// (`let _ = self.apply_dsl_input(..)`) has neither ancestor and fails.
fn mob_catalog_command_gate_is_fail_closed(
    file: &syn::File,
    spec: MobCatalogCommandGateSpec,
) -> bool {
    match spec.scope {
        MobCatalogCommandGateScope::Function(name) => {
            let Some(block) = find_named_fn_block(file, name) else {
                return false;
            };
            let mut analyzer = MobCatalogGateAnalyzer::for_block(spec.input, block);
            analyzer.visit_block(block);
            analyzer.gated
        }
        MobCatalogCommandGateScope::CommandArm(variant) => {
            let mut finder = MobCommandArmFinder {
                variant,
                input: spec.input,
                gated: false,
            };
            finder.visit_file(file);
            finder.gated
        }
    }
}

/// Locate the body block of a named production `fn` (free or impl member).
fn find_named_fn_block<'a>(file: &'a syn::File, name: &str) -> Option<&'a syn::Block> {
    struct FnFinder<'a, 'n> {
        name: &'n str,
        block: Option<&'a syn::Block>,
    }
    impl<'a> Visit<'a> for FnFinder<'a, '_> {
        fn visit_item_fn(&mut self, node: &'a syn::ItemFn) {
            if node.sig.ident == self.name {
                self.block = Some(&node.block);
            }
            syn::visit::visit_item_fn(self, node);
        }
        fn visit_impl_item_fn(&mut self, node: &'a syn::ImplItemFn) {
            if node.sig.ident == self.name {
                self.block = Some(&node.block);
            }
            syn::visit::visit_impl_item_fn(self, node);
        }
    }
    let mut finder = FnFinder { name, block: None };
    finder.visit_file(file);
    finder.block
}

/// Find every `match` arm whose pattern is `MobCommand::<variant>` and run
/// the gate analyzer over the arm body. Any gated arm satisfies the audit.
struct MobCommandArmFinder<'n> {
    variant: &'n str,
    input: &'n str,
    gated: bool,
}

impl<'a> Visit<'a> for MobCommandArmFinder<'_> {
    fn visit_arm(&mut self, node: &'a syn::Arm) {
        if pat_is_mob_command_variant(&node.pat, self.variant) {
            let mut analyzer = MobCatalogGateAnalyzer::for_expr(self.input, &node.body);
            analyzer.visit_expr(&node.body);
            if analyzer.gated {
                self.gated = true;
            }
        }
        syn::visit::visit_arm(self, node);
    }
}

fn pat_is_mob_command_variant(pat: &syn::Pat, variant: &str) -> bool {
    let path = match pat {
        syn::Pat::Struct(pat) => &pat.path,
        syn::Pat::TupleStruct(pat) => &pat.path,
        syn::Pat::Path(pat) => &pat.path,
        _ => return false,
    };
    path_ends_with(path, &["MobCommand", variant])
}

fn path_ends_with(path: &syn::Path, suffix: &[&str]) -> bool {
    let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    segments.len() >= suffix.len()
        && segments[segments.len() - suffix.len()..]
            .iter()
            .zip(suffix)
            .all(|(seg, want)| seg == want)
}

/// Scope analyzer: `gated` flips true when a gate-seam call carrying the
/// input variant sits under a `?` or `.map_err(..)` ancestor (or is the
/// probe seam). Built in two passes: first collect idents that a macro
/// assertion in the same scope structurally binds to the input variant
/// (e.g. `debug_assert!(matches!(run_flow, ..MobMachineInput::RunFlow {..}))`
/// — macro interiors have no typed AST, so their parsed token stream is the
/// structural truth available), then classify gate calls.
struct MobCatalogGateAnalyzer<'n> {
    input: &'n str,
    asserted_idents: BTreeSet<String>,
    gated: bool,
}

impl<'n> MobCatalogGateAnalyzer<'n> {
    fn for_block(input: &'n str, block: &syn::Block) -> Self {
        let mut collector = MacroAssertedIdentCollector {
            input,
            idents: BTreeSet::new(),
        };
        collector.visit_block(block);
        Self {
            input,
            asserted_idents: collector.idents,
            gated: false,
        }
    }

    fn for_expr(input: &'n str, expr: &syn::Expr) -> Self {
        let mut collector = MacroAssertedIdentCollector {
            input,
            idents: BTreeSet::new(),
        };
        collector.visit_expr(expr);
        Self {
            input,
            asserted_idents: collector.idents,
            gated: false,
        }
    }

    /// `true` when `expr`'s subtree contains a gate-seam call whose
    /// arguments carry the input variant.
    fn subtree_has_input_carrying_gate_call(&self, expr: &syn::Expr) -> bool {
        let mut finder = GateCallFinder {
            input: self.input,
            asserted_idents: &self.asserted_idents,
            found: false,
        };
        finder.visit_expr(expr);
        finder.found
    }
}

impl<'a> Visit<'a> for MobCatalogGateAnalyzer<'_> {
    fn visit_expr_try(&mut self, node: &'a syn::ExprTry) {
        if self.subtree_has_input_carrying_gate_call(&node.expr) {
            self.gated = true;
        }
        syn::visit::visit_expr_try(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'a syn::ExprMethodCall) {
        let method = node.method.to_string();
        if method == "map_err" && self.subtree_has_input_carrying_gate_call(&node.receiver) {
            self.gated = true;
        }
        if method == "probe_mob_machine_input"
            && node
                .args
                .iter()
                .any(|arg| expr_carries_mob_machine_input(arg, self.input, &self.asserted_idents))
        {
            self.gated = true;
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

/// Collect idents bound to the input variant by a macro assertion in scope.
struct MacroAssertedIdentCollector<'n> {
    input: &'n str,
    idents: BTreeSet<String>,
}

impl<'a> Visit<'a> for MacroAssertedIdentCollector<'_> {
    fn visit_macro(&mut self, node: &'a syn::Macro) {
        let compact: String = node
            .tokens
            .to_string()
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        if compact.contains(&format!("MobMachineInput::{}", self.input)) {
            collect_token_idents(node.tokens.clone(), &mut self.idents);
        }
        syn::visit::visit_macro(self, node);
    }
}

fn collect_token_idents(tokens: proc_macro2::TokenStream, idents: &mut BTreeSet<String>) {
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Ident(ident) => {
                idents.insert(ident.to_string());
            }
            proc_macro2::TokenTree::Group(group) => collect_token_idents(group.stream(), idents),
            _ => {}
        }
    }
}

/// Subtree search for a gate-seam call whose arguments carry the input.
struct GateCallFinder<'n> {
    input: &'n str,
    asserted_idents: &'n BTreeSet<String>,
    found: bool,
}

impl GateCallFinder<'_> {
    fn args_carry_input<'e>(&self, mut args: impl Iterator<Item = &'e syn::Expr>) -> bool {
        args.any(|arg| expr_carries_mob_machine_input(arg, self.input, self.asserted_idents))
    }
}

impl<'a> Visit<'a> for GateCallFinder<'_> {
    fn visit_expr_method_call(&mut self, node: &'a syn::ExprMethodCall) {
        if MOB_CATALOG_GATE_METHODS.contains(&node.method.to_string().as_str())
            && self.args_carry_input(node.args.iter())
        {
            self.found = true;
        }
        syn::visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'a syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref()
            && let Some(last) = path.path.segments.last()
            && MOB_CATALOG_GATE_METHODS.contains(&last.ident.to_string().as_str())
            && self.args_carry_input(node.args.iter())
        {
            self.found = true;
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// `true` when the expression subtree carries `MobMachineInput::<input>` —
/// either as a direct enum-variant construction/path, or as an ident the
/// scope structurally asserted to be that variant.
fn expr_carries_mob_machine_input(
    expr: &syn::Expr,
    input: &str,
    asserted_idents: &BTreeSet<String>,
) -> bool {
    struct InputCarrierFinder<'n> {
        input: &'n str,
        asserted_idents: &'n BTreeSet<String>,
        found: bool,
    }
    impl<'a> Visit<'a> for InputCarrierFinder<'_> {
        fn visit_expr_struct(&mut self, node: &'a syn::ExprStruct) {
            if path_ends_with(&node.path, &["MobMachineInput", self.input]) {
                self.found = true;
            }
            syn::visit::visit_expr_struct(self, node);
        }
        fn visit_expr_path(&mut self, node: &'a syn::ExprPath) {
            if path_ends_with(&node.path, &["MobMachineInput", self.input]) {
                self.found = true;
            }
            if node.path.segments.len() == 1
                && let Some(segment) = node.path.segments.first()
                && self.asserted_idents.contains(&segment.ident.to_string())
            {
                self.found = true;
            }
            syn::visit::visit_expr_path(self, node);
        }
    }
    let mut finder = InputCarrierFinder {
        input,
        asserted_idents,
        found: false,
    };
    finder.visit_expr(expr);
    finder.found
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowReducerFamily {
    FlowRun,
    FlowFrame,
    LoopIteration,
}

impl FlowReducerFamily {
    fn from_module(module: &str) -> Option<Self> {
        match module {
            "flow_run" => Some(Self::FlowRun),
            "flow_frame" => Some(Self::FlowFrame),
            "loop_iteration" => Some(Self::LoopIteration),
            _ => None,
        }
    }

    fn module(self) -> &'static str {
        match self {
            Self::FlowRun => "flow_run",
            Self::FlowFrame => "flow_frame",
            Self::LoopIteration => "loop_iteration",
        }
    }

    fn apply_function(self) -> &'static str {
        match self {
            Self::FlowRun => "apply_mob_machine_flow_run_command",
            Self::FlowFrame => "apply_mob_machine_flow_frame_command",
            Self::LoopIteration => "apply_mob_machine_loop_iteration_command",
        }
    }

    fn command_type(self) -> &'static str {
        match self {
            Self::FlowRun => "MobMachineFlowRunCommand",
            Self::FlowFrame => "MobMachineFlowFrameCommand",
            Self::LoopIteration => "MobMachineLoopIterationCommand",
        }
    }

    fn authority_kind(self) -> &'static str {
        match self {
            Self::FlowRun => "MobMachineFlowAuthorityKind::FlowRun",
            Self::FlowFrame => "MobMachineFlowAuthorityKind::FlowFrame",
            Self::LoopIteration => "MobMachineFlowAuthorityKind::LoopIteration",
        }
    }
}

/// Structural allow-list for direct reducer use in the `run.rs` reducer-owned
/// wrappers (K22(b) shape).
///
/// The prior implementation located the enclosing function by scanning raw
/// lines backwards for a compacted `fn`-prefixed line, re-derived the
/// function name from that single line's text, and classified the allowance
/// with `token.contains(..)` / `line.contains("authority.require(..")`
/// windows — so a comment or string literal containing the require text
/// could false-allow, and a signature wrapped across lines broke the name
/// and return-type derivation.
///
/// This version keys entirely off the AST-derived [`DirectUseAllowContext`]
/// captured at the hit: the enclosing function name, the structural
/// `authority.require(MobMachineFlowAuthorityKind::..)` facts seen earlier
/// in that body, the enclosing `impl` self type, and the structural return
/// type. Two shapes are allowed, both only in `crates/meerkat-mob/src/run.rs`:
///
/// 1. the reducer-owned apply wrapper — a `transition` use inside the
///    family's `apply_mob_machine_<family>_command` function after that
///    body structurally required the family's flow authority; and
/// 2. the typed command adapter — a reducer `Input` construction inside
///    `into_input` on the family's command type, returning `<module>::Input`.
fn flow_reducer_direct_use_is_structurally_allowed(
    path: &str,
    module: &str,
    hit: &FlowReducerHit,
) -> bool {
    if path != "crates/meerkat-mob/src/run.rs" {
        return false;
    }
    let Some(family) = FlowReducerFamily::from_module(module) else {
        return false;
    };
    let Some(context) = hit.direct_allow.as_ref() else {
        return false;
    };

    match &hit.kind {
        FlowReducerHitKind::Transition { .. } => {
            context.enclosing_fn.as_deref() == Some(family.apply_function())
                && context
                    .preceding_authority_require_kinds
                    .contains(family.authority_kind())
        }
        FlowReducerHitKind::Input { .. } => {
            context.enclosing_fn.as_deref() == Some("into_input")
                && context
                    .enclosing_impl_type_idents
                    .contains(family.command_type())
                && context
                    .fn_return_type_segments
                    .windows(2)
                    .any(|window| window[0] == family.module() && window[1] == "Input")
        }
        FlowReducerHitKind::ProjectionWrite | FlowReducerHitKind::CasStoreWrite => false,
    }
}

fn flow_reducer_projection_commit_is_structurally_allowed(
    path: &str,
    hit: &FlowReducerHit,
) -> bool {
    // K22(c): the allow decision keys off the AST-derived `CasWriteAllowContext`
    // captured at the hit (same structural resolution as the denial leg), not
    // line-text windows. Comments/strings cannot false-allow and calls split
    // across lines are still classified correctly.
    let Some(context) = hit.cas_allow.as_ref() else {
        return false;
    };
    // True when an enclosing match-arm pattern destructures the named
    // `FlowFrameLoopStorePlan` variant.
    let arm_matches = |variant: &str| {
        context.enclosing_match_arm_patterns.iter().any(|pattern| {
            let mut segments = pattern.rsplit("::");
            segments.next() == Some(variant) && segments.next() == Some("FlowFrameLoopStorePlan")
        })
    };
    match path {
        "crates/meerkat-mob/src/runtime/flow.rs" => {
            let has_authority_setup = context
                .preceding_callee_idents
                .contains("project_machine_input")
                && context
                    .preceding_callee_idents
                    .contains("from_accepted_mob_machine_input");
            let has_typed_authority_args = context
                .signature_type_idents
                .contains("MobMachineFlowRunCommand")
                && context
                    .signature_type_idents
                    .contains("MobMachineFlowAuthorityToken");
            let has_typed_authority_token_and_command_source = context
                .signature_type_idents
                .contains("MobMachineFlowAuthorityToken")
                && (context
                    .signature_type_idents
                    .contains("MobMachineFlowRunCommand")
                    || context
                        .preceding_path_idents
                        .contains("MobMachineFlowRunCommand"));
            context
                .preceding_callee_idents
                .contains("apply_mob_machine_flow_run_command")
                && (has_authority_setup
                    || has_typed_authority_args
                    || has_typed_authority_token_and_command_source)
                && context.call_arg_idents.contains("next_state")
        }
        "crates/meerkat-mob/src/runtime/actor.rs" => {
            if context.enclosing_fn.as_deref() != Some("commit_flow_frame_store_plan_in_actor") {
                return false;
            }
            if !context.fn_prepares_machine_inputs || !context.fn_commits_prepared_inputs {
                return false;
            }
            match context.cas_method.as_str() {
                "cas_flow_state" => {
                    context.call_arg_idents.contains("next_run_state")
                        && arm_matches("RunStateOnly")
                }
                "cas_frame_state" => {
                    (context.call_arg_idents.contains("next_frame")
                        && (arm_matches("FrameState") || arm_matches("SealFrame")))
                        || (context.call_arg_idents.contains("initial_frame")
                            && arm_matches("InsertFrame"))
                }
                "cas_complete_step_and_record_output" => arm_matches("CompleteStepAndRecordOutput"),
                "cas_grant_node_slot" => arm_matches("GrantNodeSlot"),
                "cas_start_loop" => arm_matches("StartLoop"),
                "cas_grant_body_frame_start" => arm_matches("GrantBodyFrameStart"),
                "cas_complete_body_frame" => arm_matches("CompleteBodyFrame"),
                "cas_loop_request_body_frame" => arm_matches("LoopRequestBodyFrame"),
                "cas_complete_loop" => arm_matches("CompleteLoop"),
                _ => false,
            }
        }
        "crates/meerkat-mob/src/runtime/flow_frame_engine.rs" => false,
        _ => false,
    }
}

pub fn collect_generated_kernel_boundary_mismatches(root: &Path) -> Result<Vec<String>> {
    let registry = CanonicalRegistry::load();
    let mut mismatches = Vec::new();
    let expected_generated = expected_generated_kernel_modules(&registry);

    for retired in retired_generated_source_paths() {
        let retired_path = root.join(retired);
        if retired_path.exists() {
            mismatches.push(format!(
                "retired generated-source/bridge path must be removed {retired}"
            ));
        }
    }

    let generated_mod = generated_kernel_mod_path(root);
    let generated_dir = generated_mod
        .parent()
        .context("generated kernel mod parent")?;
    if generated_dir.exists() {
        for entry in fs::read_dir(generated_dir)
            .with_context(|| format!("read {}", generated_dir.display()))?
        {
            let entry = entry.with_context(|| {
                format!("scan generated kernel dir {}", generated_dir.display())
            })?;
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if path.file_name().and_then(|name| name.to_str()) == Some("mod.rs") {
                continue;
            }
            if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !expected_generated.contains(stem) {
                mismatches.push(format!(
                    "stale generated kernel module must be removed {}",
                    path.display()
                ));
            }
        }
    }

    Ok(mismatches)
}

pub fn collect_production_machine_owner_relation_mismatches(root: &Path) -> Result<Vec<String>> {
    let registry = CanonicalRegistry::load();
    let relations = canonical_machine_production_owner_relations();
    collect_production_machine_owner_relation_mismatches_for_schemas(
        root,
        &registry.machines,
        &relations,
    )
}

pub fn collect_production_machine_owner_relation_mismatches_for_schemas(
    root: &Path,
    schemas: &[MachineSchema],
    relations: &[MachineProductionOwnerRelation],
) -> Result<Vec<String>> {
    let mut mismatches = Vec::new();
    let schemas_by_machine = schemas
        .iter()
        .map(|schema| (schema.machine.as_str(), schema))
        .collect::<BTreeMap<_, _>>();
    let mut relations_by_machine: BTreeMap<&str, Vec<&MachineProductionOwnerRelation>> =
        BTreeMap::new();

    for relation in relations {
        relations_by_machine
            .entry(relation.machine.as_str())
            .or_default()
            .push(relation);

        if !schemas_by_machine.contains_key(relation.machine.as_str()) {
            mismatches.push(format!(
                "production owner schema relation references untracked machine {}",
                relation.machine
            ));
            continue;
        }

        if relation.rust.crate_name == "self" || relation.rust.crate_name.trim().is_empty() {
            mismatches.push(format!(
                "production owner schema relation for {} must name a production crate, found `{}`",
                relation.machine, relation.rust.crate_name
            ));
        }
        if relation.rust.module.trim().is_empty() {
            mismatches.push(format!(
                "production owner schema relation for {} must name a Rust module",
                relation.machine
            ));
        }

        let owner_path = owner_module_file(root, &relation.rust.crate_name, &relation.rust.module)?;
        let rel_owner_path = relative_slash_path(root, &owner_path)?;
        if is_catalog_dsl_path(&rel_owner_path) {
            mismatches.push(format!(
                "production owner schema relation for {} points at catalog DSL instead of production owner: {}",
                relation.machine, rel_owner_path
            ));
        }
        if !owner_path.exists() {
            mismatches.push(format!(
                "production owner schema relation for {} points at missing owner module {}",
                relation.machine,
                owner_path.display()
            ));
        }

        let generated_slug = generated_kernel_module_slug(&relation.machine);
        let generated_kernel = generated_kernel_module_path(root, &generated_slug);
        if !generated_kernel.exists() {
            mismatches.push(format!(
                "production owner schema relation for {} has no generated kernel module {}",
                relation.machine,
                generated_kernel.display()
            ));
        }
    }

    for schema in schemas {
        let relation_count = relations_by_machine
            .get(schema.machine.as_str())
            .map_or(0, Vec::len);
        match relation_count {
            0 => mismatches.push(format!(
                "missing production owner schema relation for {}",
                schema.machine
            )),
            1 => {}
            count => mismatches.push(format!(
                "duplicate production owner schema relations for {} ({count} entries)",
                schema.machine
            )),
        }
    }

    Ok(mismatches)
}

fn retired_generated_source_paths() -> &'static [&'static str] {
    &[
        "crates/meerkat-machine-kernels/src/compat_generated.rs",
        "crates/meerkat-machine-kernels/src/generated/flow_run.rs",
        "crates/meerkat-machine-kernels/src/generated/flow_frame.rs",
        "crates/meerkat-machine-kernels/src/generated/loop_iteration.rs",
        "crates/meerkat-mob/src/generated/flow_run.rs",
        "crates/meerkat-mob/src/generated/flow_frame.rs",
        "crates/meerkat-mob/src/generated/loop_iteration.rs",
        "crates/meerkat-mob/src/generated/flow_frame_loop_driver.rs",
        "crates/meerkat-mob/src/runtime/flow_run_kernel.rs",
        "crates/meerkat-mob/src/runtime/flow_frame_kernel.rs",
        "crates/meerkat-mob/src/runtime/loop_iteration_authority.rs",
    ]
}

/// Validate every selected coverage anchor against both the on-disk code
/// location it names and the canonical schema element it claims to realize.
///
/// Two fail-closed checks run per anchor:
///
/// 1. **Symbol resolution** — the anchor's `symbol` path must exist on disk.
/// 2. **Schema-target resolution** — the anchor's typed `target` must name a
///    real schema element. A `CoverageSchemaTarget::Machine` must name a
///    machine in the canonical machine-id set; a `CoverageSchemaTarget::Route`
///    must name a route declared by the owning composition. An anchor that
///    names a machine/route absent from the schema is a generated-artifact
///    drift and pushes a mismatch (it never silently passes).
///
/// Machine targets resolve against the full canonical machine set rather than
/// the current selection, so a composition anchor that references a machine
/// bound elsewhere (e.g. `MeerkatMachine`) still resolves under a narrowed
/// `--composition` selection.
pub fn collect_coverage_anchor_mismatches(root: &Path, selection: &Selection) -> Vec<String> {
    let mut mismatches = Vec::new();

    let canonical_machine_names = canonical_machine_schemas()
        .iter()
        .map(|schema| schema.machine.as_str().to_owned())
        .collect::<BTreeSet<_>>();

    for machine in &selection.machines {
        for anchor in &machine.coverage.code_anchors {
            let path = root.join(anchor.symbol.as_str());
            if !path.exists() {
                mismatches.push(format!(
                    "missing machine coverage anchor {} for {}",
                    path.display(),
                    machine.schema.machine
                ));
            }
            // Machine coverage manifests own no routes; every anchor must
            // target a canonical machine.
            if let Err(error) = validate_machine_anchor_target(
                machine.schema.machine.as_str(),
                anchor,
                &canonical_machine_names.iter().map(String::as_str).collect(),
            ) {
                mismatches.push(error.to_string());
            }
        }
    }

    for composition in &selection.compositions {
        for anchor in &composition.coverage.code_anchors {
            let path = root.join(anchor.symbol.as_str());
            if !path.exists() {
                mismatches.push(format!(
                    "missing composition coverage anchor {} for {}",
                    path.display(),
                    composition.schema.name
                ));
            }
            if let Err(error) = validate_composition_anchor_target(
                &composition.schema,
                anchor,
                &canonical_machine_names.iter().map(String::as_str).collect(),
            ) {
                mismatches.push(error.to_string());
            }
        }
    }

    mismatches
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MachineOwnerInventoryRow {
    machine: String,
    final_mode: String,
    owner_crate: String,
}

pub fn collect_machine_inventory_mismatches(root: &Path) -> Result<Vec<String>> {
    let registry = CanonicalRegistry::load();

    // The doc-based owner/mode inventories were in docs/architecture/0.5/ which
    // has been removed (the machine schema catalog is the sole source of truth).
    // Skip those cross-reference checks when the docs don't exist.
    let impl_plan_path = root.join("docs/architecture/0.5/meerkat_0_5_implementation_plan.md");
    let strategy_path =
        root.join("docs/architecture/0.5/meerkat_machine_formalization_strategy.md");
    let owner_inventory = if impl_plan_path.exists() {
        parse_owner_inventory(&fs::read_to_string(&impl_plan_path)?)?
    } else {
        BTreeMap::new()
    };
    let final_mode_inventory = if strategy_path.exists() {
        parse_final_mode_inventory(&fs::read_to_string(&strategy_path)?)?
    } else {
        BTreeMap::new()
    };

    let mut mismatches = Vec::new();
    let registry_names: BTreeSet<String> = registry
        .machines
        .iter()
        .map(|machine| machine.machine.as_str().to_owned())
        .collect();

    // Only cross-reference against doc inventories when the docs exist.
    if !owner_inventory.is_empty() {
        let owner_names: BTreeSet<String> = owner_inventory.keys().cloned().collect();
        for machine in registry_names.difference(&owner_names) {
            mismatches.push(format!(
                "canonical machine {machine} missing from implementation plan owner map"
            ));
        }
        for machine in owner_names.difference(&registry_names) {
            mismatches.push(format!(
                "untracked machine {machine} present in implementation plan owner map"
            ));
        }
    }
    if !final_mode_inventory.is_empty() {
        let final_mode_names: BTreeSet<String> = final_mode_inventory.keys().cloned().collect();
        for machine in registry_names.difference(&final_mode_names) {
            mismatches.push(format!(
                "canonical machine {machine} missing from formalization strategy final mode table"
            ));
        }
        for machine in final_mode_names.difference(&registry_names) {
            mismatches.push(format!(
                "untracked machine {machine} present in formalization strategy final mode table"
            ));
        }
    }

    let specs_machine_root = root.join("specs/machines");
    let actual_machine_dirs = canonical_machine_dirs(&specs_machine_root)?;
    let expected_machine_dirs: BTreeSet<String> = registry
        .machines
        .iter()
        .map(|machine| machine_slug(&machine.machine))
        .collect();
    for slug in expected_machine_dirs.difference(&actual_machine_dirs) {
        mismatches.push(format!(
            "missing canonical machine artifact directory {}",
            specs_machine_root.join(slug).display()
        ));
    }
    for slug in actual_machine_dirs.difference(&expected_machine_dirs) {
        mismatches.push(format!(
            "untracked canonical machine directory {}",
            specs_machine_root.join(slug).display()
        ));
    }

    let specs_composition_root = root.join("specs/compositions");
    let actual_composition_dirs = canonical_machine_dirs(&specs_composition_root)?;
    let expected_composition_dirs: BTreeSet<String> = registry
        .compositions
        .iter()
        .map(|c| composition_slug(&c.name))
        .collect();
    for slug in expected_composition_dirs.difference(&actual_composition_dirs) {
        mismatches.push(format!(
            "missing canonical composition artifact directory {}",
            specs_composition_root.join(slug).display()
        ));
    }
    for slug in actual_composition_dirs.difference(&expected_composition_dirs) {
        mismatches.push(format!(
            "untracked canonical composition directory {}",
            specs_composition_root.join(slug).display()
        ));
    }

    for machine in &registry.machines {
        let Some(owner_row) = owner_inventory.get(machine.machine.as_str()) else {
            continue;
        };
        let Some(required_final_mode) = final_mode_inventory.get(machine.machine.as_str()) else {
            continue;
        };
        if owner_row.owner_crate != machine.rust.crate_name {
            mismatches.push(format!(
                "owner inventory mismatch for {}: docs say {}, registry says {}",
                machine.machine, owner_row.owner_crate, machine.rust.crate_name
            ));
        }
        if owner_row.final_mode != *required_final_mode {
            mismatches.push(format!(
                "final mode inventory mismatch for {}: owner map says {}, final mode table says {}",
                machine.machine, owner_row.final_mode, required_final_mode
            ));
        }
        if required_final_mode != "SchemaKernel" {
            mismatches.push(format!(
                "invalid final mode {} for {}: canonical 0.5 machine inventories must converge on SchemaKernel",
                required_final_mode, machine.machine
            ));
        }

        let slug = machine_slug(&machine.machine);
        let generated_slug = generated_kernel_module_slug(&machine.machine);
        for artifact_path in [
            machine_contract_path(root, &slug),
            machine_model_path(root, &slug),
            machine_ci_path(root, &slug),
            machine_deep_path(root, &slug),
            machine_mapping_path(root, &slug),
            generated_kernel_module_path(root, &generated_slug),
        ] {
            if !artifact_path.exists() {
                mismatches.push(format!(
                    "missing canonical machine artifact {}",
                    artifact_path.display()
                ));
            }
        }
    }

    Ok(mismatches)
}

fn canonical_machine_dirs(root: &Path) -> Result<BTreeSet<String>> {
    let mut dirs = BTreeSet::new();
    if !root.exists() {
        return Ok(dirs);
    }

    for entry in fs::read_dir(root).with_context(|| format!("read {}", root.display()))? {
        let entry = entry.with_context(|| format!("iterate {}", root.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("read file type {}", path.display()))?;
        if !file_type.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        dirs.insert(name.to_owned());
    }

    Ok(dirs)
}

fn parse_owner_inventory(contents: &str) -> Result<BTreeMap<String, MachineOwnerInventoryRow>> {
    let mut rows = BTreeMap::new();
    for row in parse_markdown_table_rows(contents, "## Canonical Machine Owner Map")? {
        if row.len() < 3 {
            bail!("owner map row must contain machine, final mode, and owner crate");
        }
        let entry = MachineOwnerInventoryRow {
            machine: row[0].clone(),
            final_mode: row[1].clone(),
            owner_crate: row[2].clone(),
        };
        if rows.insert(entry.machine.clone(), entry).is_some() {
            bail!("duplicate machine in canonical owner map");
        }
    }
    Ok(rows)
}

fn parse_final_mode_inventory(contents: &str) -> Result<BTreeMap<String, String>> {
    let mut rows = BTreeMap::new();
    for row in parse_markdown_table_rows(contents, "## Final 0.5 Machine Modes")? {
        if row.len() < 2 {
            bail!("final mode row must contain machine and required final mode");
        }
        if rows.insert(row[0].clone(), row[1].clone()).is_some() {
            bail!("duplicate machine in final mode inventory");
        }
    }
    Ok(rows)
}

fn parse_markdown_table_rows(contents: &str, heading: &str) -> Result<Vec<Vec<String>>> {
    let mut in_section = false;
    let mut rows = Vec::new();

    for line in contents.lines() {
        let trimmed = line.trim();

        if !in_section {
            if trimmed == heading {
                in_section = true;
            }
            continue;
        }

        if trimmed.starts_with("## ") && !rows.is_empty() {
            break;
        }
        if !trimmed.starts_with('|') {
            if !rows.is_empty() {
                break;
            }
            continue;
        }

        let columns: Vec<String> = trimmed
            .trim_matches('|')
            .split('|')
            .map(|column| column.trim().replace('`', ""))
            .collect();
        if columns.is_empty() {
            continue;
        }
        if columns[0] == "Machine" {
            continue;
        }
        if columns.iter().all(|column| {
            !column.is_empty() && column.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ')
        }) {
            continue;
        }
        rows.push(columns);
    }

    if rows.is_empty() {
        bail!("failed to parse markdown table under {heading}");
    }

    Ok(rows)
}

pub fn owner_module_dir(root: &Path, crate_name: &str, module: &str) -> PathBuf {
    let mut path = root.join("crates").join(crate_name).join("src");
    let mut segments = module.split("::").peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_none() {
            break;
        }
        path.push(segment);
    }
    path
}

pub fn owner_module_file(root: &Path, crate_name: &str, module: &str) -> Result<PathBuf> {
    let mut path = owner_module_dir(root, crate_name, module);
    let leaf = module
        .rsplit("::")
        .next()
        .ok_or_else(|| anyhow!("Rust module path always has a leaf segment"))?;
    path.push(format!("{leaf}.rs"));
    Ok(path)
}

fn production_rust_source_paths(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    // Workspace crates live under crates/; older fixture roots may still
    // place them directly under the root.
    let crates_dir = root.join("crates");
    let scan_root = if crates_dir.is_dir() {
        crates_dir
    } else {
        root.to_path_buf()
    };
    for entry in
        fs::read_dir(&scan_root).with_context(|| format!("read {}", scan_root.display()))?
    {
        let entry = entry.with_context(|| format!("iterate {}", scan_root.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("read file type {}", path.display()))?;
        if !file_type.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name == "meerkat" || name.starts_with("meerkat-") {
            collect_rust_source_paths(&path.join("src"), &mut paths)?;
        }
    }
    Ok(paths)
}

fn collect_rust_source_paths(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("iterate {}", dir.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("read file type {}", path.display()))?;

        if file_type.is_dir() {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if should_skip_rust_scan_dir(name) {
                continue;
            }
            collect_rust_source_paths(&path, paths)?;
            continue;
        }

        if file_type.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            paths.push(path);
        }
    }

    Ok(())
}

fn should_skip_rust_scan_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "bazel-bin"
                | "bazel-meerkat"
                | "bazel-out"
                | "bazel-testlogs"
                | "node_modules"
        )
}

fn relative_slash_path(root: &Path, path: &Path) -> Result<String> {
    Ok(path
        .strip_prefix(root)
        .with_context(|| format!("strip {} from {}", root.display(), path.display()))?
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

fn is_catalog_dsl_path(path: &str) -> bool {
    path.starts_with("crates/meerkat-machine-schema/src/catalog/dsl/")
}

pub struct CanonicalRegistry {
    machines: Vec<MachineSchema>,
    typed_catalog: TypedMachineCatalog,
    compositions: Vec<CompositionSchema>,
    machine_coverages: Vec<MachineCoverageManifest>,
    composition_coverages: Vec<CompositionCoverageManifest>,
}

impl CanonicalRegistry {
    pub fn load() -> Self {
        Self {
            machines: canonical_machine_schemas(),
            typed_catalog: canonical_typed_machine_catalog(),
            compositions: canonical_composition_schemas(),
            machine_coverages: canonical_machine_coverage_manifests(),
            composition_coverages: canonical_composition_coverage_manifests(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        let by_name = self.machine_map();
        self.typed_catalog.validate()?;
        self.validate_coverages()?;

        for machine in &self.machines {
            let typed = self
                .typed_catalog
                .machine_named(machine.machine.as_str())
                .with_context(|| {
                    format!("missing explicit typed projection for {}", machine.machine)
                })?;
            typed_projections::ensure_same_source(machine, typed)?;
            machine
                .validate()
                .with_context(|| format!("validate machine {}", machine.machine))?;
        }

        for composition in &self.compositions {
            composition
                .validate()
                .with_context(|| format!("validate composition {}", composition.name))?;

            for instance in &composition.machines {
                if !by_name.contains_key(instance.machine_name.as_str()) {
                    bail!("unknown machine in composition: {}", instance.machine_name);
                }
            }

            let machine_refs = self.machines.iter().collect::<Vec<_>>();
            composition
                .validate_against(&machine_refs)
                .with_context(|| format!("cross-validate composition {}", composition.name))?;
            self.typed_catalog.validate_composition(composition)?;
        }

        Ok(())
    }

    fn validate_coverages(&self) -> Result<()> {
        // The shared library validator owns semantic coverage; the in-repo
        // catalog validates in RequireEntries mode (every element has an
        // entry; honestly unclaimed entries stay permitted).
        validate_coverage_catalog(
            &self.machines,
            &self.compositions,
            &self.machine_coverages,
            &self.composition_coverages,
            CoverageValidationMode::RequireEntries,
        )?;
        Ok(())
    }

    fn machine_map(&self) -> BTreeMap<&str, &MachineSchema> {
        self.machines
            .iter()
            .map(|schema| (schema.machine.as_str(), schema))
            .collect()
    }

    pub fn select(&self, args: &SelectionArgs) -> Result<Selection> {
        if !args.all && args.machines.is_empty() && args.compositions.is_empty() {
            bail!("select --all or provide at least one --machine/--composition");
        }

        let machine_entries = self
            .machines
            .iter()
            .map(|schema| {
                let coverage = self
                    .machine_coverages
                    .iter()
                    .find(|item| item.machine == schema.machine)
                    .ok_or_else(|| {
                        anyhow!("missing validated machine coverage for {}", schema.machine)
                    })?
                    .clone();
                Ok(MachineEntry {
                    slug: machine_slug(&schema.machine),
                    schema: schema.clone(),
                    typed_schema: self
                        .typed_catalog
                        .machine_named(schema.machine.as_str())
                        .with_context(|| {
                            format!("missing explicit typed projection for {}", schema.machine)
                        })?
                        .clone(),
                    coverage,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        let composition_entries = self
            .compositions
            .iter()
            .map(|schema| {
                let coverage = self
                    .composition_coverages
                    .iter()
                    .find(|item| item.composition == schema.name)
                    .ok_or_else(|| {
                        anyhow!("missing validated composition coverage for {}", schema.name)
                    })?
                    .clone();
                Ok(CompositionEntry {
                    slug: composition_slug(&schema.name),
                    schema: schema.clone(),
                    coverage,
                })
            })
            .collect::<Result<Vec<_>>>()?;

        let machines = if args.all {
            machine_entries
        } else {
            select_machines(&machine_entries, &args.machines)?
        };

        let compositions = if args.all {
            composition_entries
        } else {
            select_compositions(&composition_entries, &args.compositions)?
        };

        Ok(Selection {
            machines,
            compositions,
        })
    }
}

pub struct Selection {
    pub machines: Vec<MachineEntry>,
    pub compositions: Vec<CompositionEntry>,
}

#[derive(Clone)]
pub struct MachineEntry {
    pub slug: String,
    pub schema: MachineSchema,
    typed_schema: TypedMachineSchema,
    pub coverage: MachineCoverageManifest,
}

impl MachineEntry {
    fn typed_projection(&self) -> Result<&TypedMachineSchema> {
        typed_projections::ensure_same_source(&self.schema, &self.typed_schema)?;
        Ok(&self.typed_schema)
    }
}

#[derive(Clone)]
pub struct CompositionEntry {
    pub slug: String,
    pub schema: CompositionSchema,
    pub coverage: CompositionCoverageManifest,
}

fn select_machines(entries: &[MachineEntry], requested: &[String]) -> Result<Vec<MachineEntry>> {
    if requested.is_empty() {
        return Ok(Vec::new());
    }

    requested
        .iter()
        .map(|wanted| {
            entries
                .iter()
                .find(|entry| {
                    entry.schema.machine.as_str() == wanted.as_str()
                        || entry.slug == *wanted
                        || legacy_machine_slug(&entry.schema.machine) == Some(wanted.as_str())
                        || entry.schema.machine.as_str().strip_suffix("Machine")
                            == Some(wanted.as_str())
                })
                .cloned()
                .ok_or_else(|| anyhow!("unknown machine selection `{wanted}`"))
        })
        .collect()
}

fn select_compositions(
    entries: &[CompositionEntry],
    requested: &[String],
) -> Result<Vec<CompositionEntry>> {
    if requested.is_empty() {
        return Ok(Vec::new());
    }

    requested
        .iter()
        .map(|wanted| {
            entries
                .iter()
                .find(|entry| {
                    entry.schema.name.as_str() == wanted.as_str() || entry.slug == *wanted
                })
                .cloned()
                .ok_or_else(|| anyhow!("unknown composition selection `{wanted}`"))
        })
        .collect()
}

fn resolve_skip_tlc_compositions(
    selection: &Selection,
    requested: &[String],
) -> Result<BTreeSet<String>> {
    if requested.is_empty() {
        return Ok(BTreeSet::new());
    }

    requested
        .iter()
        .map(|wanted| {
            selection
                .compositions
                .iter()
                .find(|entry| {
                    entry.schema.name.as_str() == wanted.as_str() || entry.slug == *wanted
                })
                .map(|entry| entry.slug.clone())
                .ok_or_else(|| anyhow!("unknown selected composition for TLC skip `{wanted}`"))
        })
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct TlcCoverageSummary {
    counts_by_operator: BTreeMap<String, TlcCoverageCounts>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct TlcCoverageCounts {
    pub truth_hits: u64,
    pub evaluations: u64,
}

pub fn merge_tlc_coverage(target: &mut TlcCoverageSummary, other: Option<&TlcCoverageSummary>) {
    let Some(other) = other else {
        return;
    };

    for (operator, counts) in &other.counts_by_operator {
        target
            .counts_by_operator
            .entry(operator.clone())
            .and_modify(|existing| {
                existing.truth_hits = existing.truth_hits.max(counts.truth_hits);
                existing.evaluations = existing.evaluations.max(counts.evaluations);
            })
            .or_insert(*counts);
    }
}

/// Prune a generated TLA+ module to the definitions reachable from the roots
/// a TLC config names (SPECIFICATION, INIT/NEXT, invariants, properties,
/// constraints, and `<-` operator substitutions), plus whatever an
/// always-kept block names. Column-0 blocks are kept in order: the module
/// header, declarations and unrecognised blocks always, a definition (and its
/// `RECURSIVE` declaration) only if reachable, `THEOREM`s never (TLC does not
/// check them, and they reference the full `Spec`). Reachability scans
/// identifiers, so it over-approximates: an unused operator can be kept, a
/// used one is never dropped, and TLC's semantics for the config are those of
/// the full module.
pub fn prune_tla_module_for_cfg(module: &str, cfg: &str) -> String {
    // Identifiers start with a letter. In particular the `_` of a TLA+
    // subscript (`[][Next]_vars`) is not part of the identifier `vars`.
    fn is_ident_start(byte: u8) -> bool {
        byte.is_ascii_alphabetic()
    }
    fn identifiers(text: &str) -> impl Iterator<Item = &str> {
        let bytes = text.as_bytes();
        let mut index = 0;
        std::iter::from_fn(move || {
            while index < bytes.len() {
                if is_ident_start(bytes[index]) {
                    let start = index;
                    while index < bytes.len()
                        && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
                    {
                        index += 1;
                    }
                    return Some(&text[start..index]);
                }
                index += 1;
            }
            None
        })
    }
    fn defined_name(header: &str) -> Option<&str> {
        let name = identifiers(header).next()?;
        if !header.starts_with(name) {
            return None;
        }
        let rest = header[name.len()..].trim_start();
        let rest = if let Some(params) = rest.strip_prefix('(') {
            params.split_once(')')?.1.trim_start()
        } else {
            rest
        };
        rest.starts_with("==").then_some(name)
    }

    // Split into column-0 blocks; a line starting with anything other than an
    // identifier or a module delimiter continues the previous block.
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    for line in module.lines() {
        let starts = line
            .as_bytes()
            .first()
            .is_some_and(|&byte| is_ident_start(byte))
            || line.starts_with("----")
            || line.starts_with("====");
        match blocks.last_mut() {
            Some(block) if !starts => block.push(line),
            _ => blocks.push(vec![line]),
        }
    }

    enum Block<'a> {
        Keep,
        Drop,
        Recursive(&'a str),
        Definition(&'a str),
    }
    let kinds = blocks
        .iter()
        .map(|block| {
            let header = block[0];
            if ["----", "====", "EXTENDS", "CONSTANT", "VARIABLE"]
                .iter()
                .any(|prefix| header.starts_with(prefix))
            {
                Block::Keep
            } else if header.starts_with("THEOREM") {
                Block::Drop
            } else if let Some(rest) = header.strip_prefix("RECURSIVE") {
                identifiers(rest)
                    .next()
                    .map_or(Block::Keep, Block::Recursive)
            } else {
                defined_name(header).map_or(Block::Keep, Block::Definition)
            }
        })
        .collect::<Vec<_>>();
    let mut definitions: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, kind) in kinds.iter().enumerate() {
        if let Block::Definition(name) = kind {
            definitions.entry(name).or_default().push(index);
        }
    }

    let mut roots = Vec::new();
    let mut section = "";
    for raw in cfg.lines() {
        let line = raw.split("\\*").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let first = words.next().unwrap_or("");
        let rest: Vec<&str> = if first.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
            section = first;
            words.collect()
        } else {
            line.split_whitespace().collect()
        };
        if section.starts_with("CONSTANT") {
            if let Some((_, operator)) = line.split_once("<-") {
                roots.push(operator.trim());
            }
            continue;
        }
        roots.extend(rest);
    }
    // Blocks that are always kept (declarations and anything unrecognised,
    // such as an ASSUME) must still resolve, so what they name is a root too.
    for (block, kind) in blocks.iter().zip(&kinds) {
        if matches!(kind, Block::Keep) {
            roots.extend(block.iter().flat_map(|line| identifiers(line)));
        }
    }

    let mut keep = BTreeSet::new();
    let mut stack = roots
        .into_iter()
        .filter(|root| definitions.contains_key(root))
        .collect::<Vec<_>>();
    while let Some(name) = stack.pop() {
        if !keep.insert(name) {
            continue;
        }
        for &index in &definitions[name] {
            for line in &blocks[index] {
                for ident in identifiers(line) {
                    if definitions.contains_key(ident) && !keep.contains(ident) {
                        stack.push(ident);
                    }
                }
            }
        }
    }

    let mut pruned = String::new();
    for (block, kind) in blocks.iter().zip(&kinds) {
        let retained = match kind {
            Block::Keep => true,
            Block::Drop => false,
            Block::Recursive(name) | Block::Definition(name) => keep.contains(name),
        };
        if retained {
            for line in block {
                pruned.push_str(line);
                pruned.push('\n');
            }
        }
    }
    pruned
}

/// Output and outcome of one TLC child, captured so concurrent runs can be
/// reported in a fixed order.
struct TlcCapture {
    output: String,
    result: Result<Option<TlcCoverageSummary>>,
}

/// Keep preparation failures separate from dispatch-time integrity failures.
#[cfg(test)]
fn prepare_guard_prefix_inputs<'a>(
    original_dir: &Path,
    schema: &'a MachineSchema,
    profile: VerifyProfile,
) -> Result<Option<guard_prefix_artifacts::PreparedInputs<'a>>> {
    guard_prefix_artifacts::prepare(original_dir, schema, profile)
}

fn run_tlc_capture(
    dir: &Path,
    slug: &str,
    config_name: &str,
    profile: VerifyProfile,
    budget: TlcRunBudget,
    require_coverage: bool,
) -> TlcCapture {
    let mut output = String::new();
    let result = run_tlc_capture_inner(
        dir,
        slug,
        config_name,
        profile,
        budget,
        require_coverage,
        &mut output,
    );
    TlcCapture { output, result }
}

fn run_tlc_capture_inner(
    dir: &Path,
    slug: &str,
    config_name: &str,
    profile: VerifyProfile,
    budget: TlcRunBudget,
    require_coverage: bool,
    output: &mut String,
) -> Result<Option<TlcCoverageSummary>> {
    let model = dir.join(if config_name.starts_with("exclusivity-") {
        "exclusivity.tla"
    } else {
        "model.tla"
    });
    let config = dir.join(config_name);

    if !model.exists() || !config.exists() {
        bail!(
            "missing checked-in model/config for {slug} at {} / {}",
            model.display(),
            config.display()
        );
    }

    if which::which("tlc").is_err() {
        bail!("tlc not on PATH; machine-verify requires the TLC CLI");
    }

    let root = repo_root()?;
    let metadir = verification_metadir(slug, profile)?;
    fs::create_dir_all(&metadir)
        .with_context(|| format!("create TLC metadir {}", metadir.display()))?;

    // A witness config reaches only a slice of the generated model; the
    // largest composition models (tens of MiB of TLA+) need far more heap for
    // SANY to process in full than the witness ever explores. Run TLC on the
    // module pruned to the definitions the config's roots reach (semantics
    // unchanged: TLC evaluates only reachable operators).
    let mut pruned_model_text = None;
    let model = if config_name.starts_with("witness-") {
        let full = fs::read_to_string(&model)
            .with_context(|| format!("read TLC model {}", model.display()))?;
        let cfg = fs::read_to_string(&config)
            .with_context(|| format!("read TLC config {}", config.display()))?;
        let pruned = prune_tla_module_for_cfg(&full, &cfg);
        let pruned_dir = metadir.join("pruned-model");
        fs::create_dir_all(&pruned_dir)
            .with_context(|| format!("create {}", pruned_dir.display()))?;
        let pruned_path = pruned_dir.join("model.tla");
        fs::write(&pruned_path, &pruned)
            .with_context(|| format!("write {}", pruned_path.display()))?;
        pruned_model_text = Some(pruned);
        pruned_path
    } else {
        model
    };

    let mut cmd = Command::new("tlc");
    cmd.arg("-workers")
        .arg(budget.workers.to_string())
        .args(if require_coverage {
            vec!["-coverage", "1"]
        } else {
            Vec::new()
        })
        .arg("-metadir")
        .arg(&metadir)
        .arg("-config")
        .arg(&config)
        .arg(&model)
        .current_dir(&root)
        .env("JAVA_TOOL_OPTIONS", job_java_tool_options(&budget))
        .env(
            "JDK_JAVA_OPTIONS",
            merged_jdk_java_options(&job_java_tool_options(&budget)),
        );

    let run =
        run_tlc_with_cap(&mut cmd, budget.cap).with_context(|| format!("run tlc for {slug}"))?;

    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    output.push_str(&stdout);
    output.push_str(&stderr);

    let combined = format!("{stdout}\n{stderr}");

    if let Err(err) = fs::remove_dir_all(&metadir) {
        output.push_str(&format!(
            "warning: failed to remove TLC metadir {}: {err:#}\n",
            metadir.display()
        ));
    }

    match run.status {
        None => {
            return Err(TlcRunError::Incomplete {
                slug: slug.to_owned(),
                config: config_name.to_owned(),
                cap_secs: budget.cap.as_secs(),
            }
            .into());
        }
        Some(status) if !tlc_run_succeeded(&status) => {
            if combined.contains("Java ran out of memory")
                || combined.contains("java.lang.OutOfMemoryError")
                || combined.contains("Java heap space")
            {
                output.push_str(
                    "TLC JVM memory exhausted: verification FAILED. Preserve the measured JVM \
                     settings; use a larger runner with a measured heap budget or split the model \
                     into bounded profiles. Raising the time cap does not fix a heap failure.\n",
                );
            }
            return Err(TlcRunError::Failed {
                slug: slug.to_owned(),
                config: config_name.to_owned(),
                status,
            }
            .into());
        }
        Some(_) => {}
    }

    let coverage = if require_coverage {
        let model_text = match pruned_model_text {
            Some(text) => text,
            None => fs::read_to_string(&model)
                .with_context(|| format!("read TLC model {}", model.display()))?,
        };
        Some(parse_tlc_coverage_with_model(&combined, &model_text))
    } else {
        None
    };

    Ok(coverage)
}

pub fn tlc_run_succeeded(status: &ExitStatus) -> bool {
    status.success()
}

/// Default per-run TLC wall-clock cap when neither `--tlc-run-cap-secs` nor
/// `TLC_RUN_CAP_SECS` is set.
pub const DEFAULT_TLC_RUN_CAP_SECS: u64 = 900;

/// Worker count and per-run wall-clock cap shared by every TLC child that
/// `machine-verify` launches.
#[derive(Debug, Clone, Copy)]
pub struct TlcRunBudget {
    pub workers: usize,
    pub cap: Duration,
    /// `-XX:ParallelGCThreads` for this TLC JVM; set only when several TLC
    /// JVMs run concurrently, so they cannot oversubscribe the cores.
    pub gc_threads: Option<usize>,
    /// `-Xmx` (MiB) for this TLC JVM: the whole heap budget for a lone JVM,
    /// an equal share for concurrent ones, so N of them cannot oversubscribe
    /// memory on a small machine.
    pub heap_mb: Option<u64>,
}

impl TlcRunBudget {
    fn resolve(workers: Option<usize>, cap_secs: Option<u64>) -> Result<Self> {
        let cap_secs = match cap_secs {
            Some(secs) => secs,
            None => match env::var("TLC_RUN_CAP_SECS") {
                Ok(raw) => raw.trim().parse::<u64>().with_context(|| {
                    format!("TLC_RUN_CAP_SECS must be whole seconds, got `{raw}`")
                })?,
                Err(_) => DEFAULT_TLC_RUN_CAP_SECS,
            },
        };
        if cap_secs == 0 {
            bail!("the TLC per-run cap must be at least one second");
        }
        Ok(Self {
            workers: resolve_tlc_workers(workers)?,
            cap: Duration::from_secs(cap_secs),
            gc_threads: None,
            heap_mb: None,
        })
    }

    /// Split this budget across `jobs` independent TLC runs. The total worker
    /// count (TLC_WORKERS or the core count) is divided so the sum of
    /// concurrent workers never exceeds it: each job keeps at least
    /// `MIN_WORKERS_PER_PARALLEL_JOB` workers, so a small budget degrades to
    /// fewer concurrent jobs rather than starved ones (a 4-worker budget runs
    /// sequentially, exactly as before), and at most `MAX_CONCURRENT_TLC_JOBS`
    /// run at once, so a large budget gives each job more workers. Concurrent JVMs also get GC threads
    /// proportional to their workers and an equal share of the heap budget.
    pub fn split_for_jobs(self, jobs: usize) -> (usize, Self) {
        self.split_for_jobs_with_heap(jobs, tlc_heap_budget_mb())
    }

    fn split_for_jobs_with_heap(self, jobs: usize, heap_budget_mb: Option<u64>) -> (usize, Self) {
        let mut concurrency = (self.workers / MIN_WORKERS_PER_PARALLEL_JOB)
            .clamp(1, jobs.clamp(1, MAX_CONCURRENT_TLC_JOBS));
        // Every concurrent JVM must get at least MIN_HEAP_MB_PER_PARALLEL_JOB
        // (the largest model TLC parses in full needs it), so a small heap
        // budget runs fewer jobs at once rather than starving them.
        if let Some(total) = heap_budget_mb {
            let by_heap =
                usize::try_from(total / MIN_HEAP_MB_PER_PARALLEL_JOB).unwrap_or(usize::MAX);
            concurrency = concurrency.min(by_heap.max(1));
        }
        if concurrency == 1 {
            // A lone JVM keeps the default GC threads but still gets the whole
            // heap budget rather than the JVM default (a quarter of RAM), so
            // the heap follows TLC_HEAP_BUDGET_MB on every machine.
            return (
                1,
                Self {
                    heap_mb: heap_budget_mb,
                    ..self
                },
            );
        }
        let workers = (self.workers / concurrency).max(1);
        let heap_mb = heap_budget_mb.map(|total| total / concurrency as u64);
        (
            concurrency,
            Self {
                workers,
                cap: self.cap,
                gc_threads: Some(workers),
                heap_mb,
            },
        )
    }
}

/// Smallest worker share a concurrently scheduled TLC job receives.
pub const MIN_WORKERS_PER_PARALLEL_JOB: usize = 4;

/// Most TLC JVMs the lane runs at once. The lane's time is set by its few
/// long sweeps, whose TLC time scales with their workers, while the dozens of
/// other jobs take seconds; spreading a large budget over more JVMs starves
/// the long sweeps. On a 192-core host the lane took 421 s at 42 concurrent
/// x 4 workers, 239 s at 14 x 13 and 210 s at 8 x 23.
pub const MAX_CONCURRENT_TLC_JOBS: usize = 8;

/// Smallest heap (MiB) a concurrently scheduled TLC JVM receives. The
/// largest model TLC still parses in full is meerkat_machine (about 9 MiB of
/// TLA+, also extended by the two lane audits): at 4 GiB SANY processes it
/// and the jobs run at full speed, at 3 GiB the live-context audit thrashes
/// in GC (483 s instead of 69 s) and at 2 GiB both audits run out of memory.
/// Witnesses run on pruned models (see `prune_tla_module_for_cfg`) and fit
/// in 2 GiB.
pub const MIN_HEAP_MB_PER_PARALLEL_JOB: u64 = 4 * 1024;

/// Total heap (MiB) shared by concurrently running TLC JVMs: TLC_HEAP_BUDGET_MB,
/// or half of physical memory. `None` when neither is known, in which case
/// each JVM keeps its default heap.
fn tlc_heap_budget_mb() -> Option<u64> {
    if let Ok(raw) = env::var("TLC_HEAP_BUDGET_MB")
        && let Ok(mb) = raw.trim().parse::<u64>()
    {
        return Some(mb.max(256));
    }
    physical_memory_mb().map(|mb| mb / 2)
}

fn physical_memory_mb() -> Option<u64> {
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        return meminfo
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|kib| kib.parse::<u64>().ok())
            .map(|kib| kib / 1024);
    }
    let output = Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .ok()
        .map(|bytes| bytes / (1024 * 1024))
}

/// Typed outcome of a TLC run that did not pass.
#[derive(Debug)]
pub enum TlcRunError {
    /// The run hit the harness per-run cap and was killed. The state space was
    /// not exhausted, so this is never a pass.
    Incomplete {
        slug: String,
        config: String,
        cap_secs: u64,
    },
    /// TLC exited non-zero: a deadlock (11), an invariant or property
    /// violation (12, 13), or a model error.
    Failed {
        slug: String,
        config: String,
        status: ExitStatus,
    },
}

impl std::fmt::Display for TlcRunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Incomplete {
                slug,
                config,
                cap_secs,
            } => write!(
                f,
                "TLC INCOMPLETE for {slug} ({config}): hit the {cap_secs} s per-run cap and was \
                 killed; an unexhausted state space is not a pass"
            ),
            Self::Failed {
                slug,
                config,
                status,
            } => write!(f, "tlc failed for {slug} ({config}): {status}"),
        }
    }
}

impl std::error::Error for TlcRunError {}

struct CappedTlcRun {
    /// `None` when the run hit the cap and was killed.
    status: Option<ExitStatus>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

/// Run a TLC child, draining its output concurrently, and kill it once `cap`
/// elapses. The `tlc` launcher `exec`s the JVM, so the kill reaches TLC.
fn run_tlc_with_cap(cmd: &mut Command, cap: Duration) -> Result<CappedTlcRun> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn tlc")?;
    let mut stdout_pipe = child.stdout.take().context("tlc stdout pipe")?;
    let mut stderr_pipe = child.stderr.take().context("tlc stderr pipe")?;
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut stdout_pipe, &mut buf).map(|_| buf)
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        std::io::Read::read_to_end(&mut stderr_pipe, &mut buf).map(|_| buf)
    });
    let deadline = Instant::now() + cap;
    let status = loop {
        if let Some(status) = child.try_wait().context("poll tlc")? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            child.kill().context("kill capped tlc")?;
            child.wait().context("reap capped tlc")?;
            break None;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| anyhow!("tlc stdout reader panicked"))?
        .context("read tlc stdout")?;
    let stderr = stderr_reader
        .join()
        .map_err(|_| anyhow!("tlc stderr reader panicked"))?
        .context("read tlc stderr")?;
    Ok(CappedTlcRun {
        status,
        stdout,
        stderr,
    })
}

/// Run one composition witness with TLC coverage and require proof that its
/// script completed. Returns the witness run's coverage on success.
///
/// TLC exit 0 is not enough: the witness state constraint can truncate the
/// search before the script finishes, and the generated witness invariants are
/// all `WitnessScriptComplete => ...`, which hold vacuously in that case.
/// Deadlock (exit 11) and invariant violation (exit 12) already fail through
/// the TLC process status.
fn verify_composition_witness(
    root: &Path,
    composition: &CompositionEntry,
    witness: &CompositionWitness,
    budget: TlcRunBudget,
) -> Result<TlcCoverageSummary> {
    let (output, result) = verify_composition_witness_capture(root, composition, witness, budget);
    print!("{output}");
    result
}

fn verify_composition_witness_capture(
    root: &Path,
    composition: &CompositionEntry,
    witness: &CompositionWitness,
    budget: TlcRunBudget,
) -> (String, Result<TlcCoverageSummary>) {
    let config_name = composition_witness_cfg_name(&witness.name);
    // Witness runs always use the coverage-instrumented (Deep) invocation:
    // completion is proven from the coverage of the satisfied-stutter action.
    let capture = run_tlc_capture(
        &composition_dir(root, &composition.slug),
        &composition.slug,
        &config_name,
        VerifyProfile::Deep,
        budget,
        true,
    );
    let result = witness_completion_result(composition, witness, capture.result);
    (capture.output, result)
}

fn witness_completion_result(
    composition: &CompositionEntry,
    witness: &CompositionWitness,
    run: Result<Option<TlcCoverageSummary>>,
) -> Result<TlcCoverageSummary> {
    let coverage = run
        .with_context(|| {
            format!(
                "witness {} of composition {}",
                witness.name, composition.schema.name
            )
        })?
        .ok_or_else(|| {
            anyhow!(
                "witness {} of composition {} produced no TLC coverage",
                witness.name,
                composition.schema.name
            )
        })?;
    ensure_witness_completed(composition.schema.name.as_str(), witness, &coverage)?;
    Ok(coverage)
}

/// Name of the generated action that is enabled exactly when a witness has
/// completed: `WitnessScriptComplete_<w>` plus every declared condition for a
/// scripted witness, or every declared condition for an unscripted one. It
/// mirrors the codegen identifier rule; `witness_completion_operator_names_
/// match_checked_in_models` pins it against the checked-in models.
pub fn witness_satisfied_stutter_operator_name(witness: &str) -> String {
    let ident: String = witness
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!("WitnessSatisfiedStutter_{ident}")
}

/// A witness with no script and no expected routes, scheduler rules, states,
/// transitions or transition order renders its satisfied stutter as `FALSE`:
/// it has nothing to complete and proves nothing.
pub fn witness_declares_no_conditions(witness: &CompositionWitness) -> bool {
    witness.preload_inputs.is_empty()
        && witness.expected_routes.is_empty()
        && witness.expected_scheduler_rules.is_empty()
        && witness.expected_states.is_empty()
        && witness.expected_transitions.is_empty()
        && witness.expected_transition_order.is_empty()
}

/// Fail unless the witness's satisfied-stutter action generated at least one
/// state, which TLC only evaluates from an explored state where the witness
/// completed. A missing coverage line fails closed.
pub fn ensure_witness_completed(
    composition: &str,
    witness: &CompositionWitness,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    if witness_declares_no_conditions(witness) {
        bail!(
            "witness {} of composition {} is vacuous: it declares no script inputs, routes, \
             scheduler rules, states or transitions, so TLC cannot prove anything for it",
            witness.name,
            composition
        );
    }
    let operator = witness_satisfied_stutter_operator_name(witness.name.as_str());
    match coverage.counts_by_operator.get(&operator) {
        None => bail!(
            "witness {} of composition {}: TLC coverage has no {operator} action, \
             so completion cannot be proven",
            witness.name,
            composition
        ),
        Some(counts) if counts.evaluations == 0 => bail!(
            "witness {} of composition {} never completed: {operator} generated 0 states \
             (the script was truncated by the witness state constraint or never finished)",
            witness.name,
            composition
        ),
        Some(_) => Ok(()),
    }
}

/// Arguments for `machine-verify-witness`.
#[derive(Debug, Clone, Args)]
pub struct VerifyWitnessArgs {
    /// Composition name that declares the witness.
    #[arg(long)]
    composition: String,
    /// Witness name inside the composition.
    #[arg(long)]
    witness: String,
    /// TLC worker count. Defaults to local core count or TLC_WORKERS.
    #[arg(long)]
    workers: Option<usize>,
    /// Wall-clock cap for the TLC run, in seconds. Defaults to
    /// TLC_RUN_CAP_SECS or 900; a run that hits it fails as INCOMPLETE.
    #[arg(long)]
    tlc_run_cap_secs: Option<u64>,
}

/// Run a single composition witness through the completion-proving harness,
/// after drift validation of its composition. Used by the canonical TLC lane
/// for witnesses whose composition is otherwise skipped for full TLC.
pub fn machine_verify_witness(args: VerifyWitnessArgs) -> Result<()> {
    let registry = CanonicalRegistry::load();
    registry.validate()?;
    let selection = registry.select(&SelectionArgs {
        all: false,
        machines: Vec::new(),
        compositions: vec![args.composition.clone()],
    })?;
    let root = repo_root()?;
    ensure_no_drift(&root, &selection)?;
    let composition = selection
        .compositions
        .first()
        .ok_or_else(|| anyhow!("unknown composition {}", args.composition))?;
    let witness = composition
        .schema
        .witnesses
        .iter()
        .find(|witness| witness.name.as_str() == args.witness)
        .ok_or_else(|| {
            anyhow!(
                "composition {} declares no witness {}",
                composition.schema.name,
                args.witness
            )
        })?;
    let budget = TlcRunBudget::resolve(args.workers, args.tlc_run_cap_secs)?;
    verify_composition_witness(&root, composition, witness, budget)?;
    println!(
        "witness {} of composition {} completed under TLC",
        witness.name, composition.schema.name
    );
    Ok(())
}

fn machine_exclusivity_transition_names(
    schema: &impl ExclusivityProjection,
) -> Result<BTreeMap<String, String>> {
    schema.transition_names()
}

fn machine_requires_transition_coverage(
    schema: &impl ExclusivityProjection,
    profile: VerifyProfile,
) -> bool {
    matches!(profile, VerifyProfile::Deep) || schema.requires_ci_transition_coverage()
}

/// The structural guard test owns this baseline. Read its literal with the
/// Rust parser, rather than maintaining a second list of unresolved pairs.
/// This is only used by the explicit companion lane in a repository checkout.
fn read_exclusivity_baseline(root: &Path) -> Result<Vec<ExclusivityPair>> {
    let source = fs::read_to_string(
        root.join("crates/meerkat-machine-schema/tests/transition_arm_exclusivity.rs"),
    )?;
    let file = syn::parse_file(&source)?;
    let literal = file
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Const(item) if item.ident == "BASELINE" => match item.expr.as_ref() {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(value),
                    ..
                }) => Some(value.value()),
                _ => None,
            },
            _ => None,
        })
        .context("structural exclusivity BASELINE must be a string literal")?;
    parse_exclusivity_baseline(&literal)
}

#[derive(Debug, Clone)]
struct ExclusivityPair {
    machine: String,
    phase: String,
    trigger: String,
    first: String,
    second: String,
}

fn parse_exclusivity_baseline(literal: &str) -> Result<Vec<ExclusivityPair>> {
    let mut pairs = Vec::new();
    let mut seen = BTreeSet::new();
    for line in literal
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let [machine, phase, trigger, first, second, _reason] = fields.as_slice() else {
            bail!("invalid structural exclusivity baseline row: {line}");
        };
        if first >= second || !seen.insert(fields[..5].join(" ")) {
            bail!("unordered or duplicate structural exclusivity baseline row: {line}");
        }
        pairs.push(ExclusivityPair {
            machine: (*machine).into(),
            phase: (*phase).into(),
            trigger: (*trigger).into(),
            first: (*first).into(),
            second: (*second).into(),
        });
    }
    if pairs.is_empty() {
        bail!("empty structural exclusivity baseline");
    }
    Ok(pairs)
}

#[derive(Debug, PartialEq, Eq)]
struct ExclusivityDomainCensus {
    total: usize,
    empty: usize,
}

fn exclusivity_trigger(arm: &meerkat_machine_schema::TransitionSchema) -> String {
    let namespace = if matches!(arm.on, meerkat_machine_schema::TriggerMatch::Signal { .. }) {
        "signal"
    } else {
        "input"
    };
    format!("{namespace}:{}", arm.on.variant_str())
}

/// The companion prints TLC's evaluation of its actual payload domains.
/// This deliberately does not call eligible pairs "covered": state bounds,
/// guards and representative values can still prevent a check from firing.
fn exclusivity_domain_census(
    schema: &MachineSchema,
    baseline: &[ExclusivityPair],
    output: &str,
) -> Result<ExclusivityDomainCensus> {
    let expected = schema
        .transitions
        .iter()
        .map(exclusivity_trigger)
        .collect::<BTreeSet<_>>();
    let mut domains = BTreeMap::new();
    for line in output.lines() {
        let line = line.trim().trim_matches('"');
        let Some(row) = line.strip_prefix("MEERKAT_EXCLUSIVITY_DOMAIN ") else {
            continue;
        };
        let fields = row.split_whitespace().collect::<Vec<_>>();
        let [trigger, status] = fields.as_slice() else {
            bail!("invalid TLC domain census row: {row}");
        };
        let eligible = match *status {
            "eligible" => true,
            "empty" => false,
            _ => bail!("invalid TLC domain status: {row}"),
        };
        if !expected.contains(*trigger) || domains.insert((*trigger).to_owned(), eligible).is_some()
        {
            bail!("unknown or duplicate TLC domain census trigger: {trigger}");
        }
    }
    if domains.keys().cloned().collect::<BTreeSet<_>>() != expected {
        bail!(
            "TLC domain census is incomplete: {} of {} triggers reported",
            domains.len(),
            expected.len()
        );
    }
    let mut census = ExclusivityDomainCensus { total: 0, empty: 0 };
    for pair in baseline
        .iter()
        .filter(|pair| pair.machine == schema.machine.as_str())
    {
        for name in [&pair.first, &pair.second] {
            if !schema.transitions.iter().any(|arm| {
                arm.name.as_str() == name
                    && exclusivity_trigger(arm) == pair.trigger
                    && arm.from.iter().any(|phase| phase.as_str() == pair.phase)
            }) {
                bail!(
                    "stale structural baseline pair: {} {} {} {name}",
                    pair.machine,
                    pair.phase,
                    pair.trigger
                );
            }
        }
        census.total += 1;
        if !domains[&pair.trigger] {
            census.empty += 1;
        }
    }
    Ok(census)
}

fn check_exclusivity_domain_ratchet(
    schema: &MachineSchema,
    profile: VerifyProfile,
    census: &ExclusivityDomainCensus,
) -> Result<()> {
    // Review any decrease by lowering this ceiling. Every other machine has
    // zero allowance, so new empty-domain holes fail without being listed.
    // Mob includes pairs whose record domains alias empty *ValuesCi
    // operators, as evaluated by TLC (not just literal {} in the config).
    let ceiling = match (profile, schema.machine.as_str()) {
        (VerifyProfile::Ci, "MeerkatMachine") => 63,
        (VerifyProfile::Ci, "MobMachine") => 59,
        _ => 0,
    };
    if census.empty > ceiling {
        bail!(
            "unresolved pairs blocked by empty payload domains increased: {} > {ceiling}",
            census.empty
        );
    }
    Ok(())
}

fn has_unresolved_exclusivity_pairs(schema: &MachineSchema, baseline: &[ExclusivityPair]) -> bool {
    baseline
        .iter()
        .any(|pair| pair.machine == schema.machine.as_str())
}

#[derive(Debug, PartialEq, Eq)]
struct ExclusivityActionCensus {
    total: usize,
    neither: usize,
    both: usize,
}

/// Aggregate checked-action successors are a proxy for whether the check was
/// examined from either side. An action spanning phases does not prove which
/// source phase fired; this is deliberately separate from domain eligibility.
fn exclusivity_action_census(
    schema: &MachineSchema,
    baseline: &[ExclusivityPair],
    coverage: &TlcCoverageSummary,
) -> ExclusivityActionCensus {
    let fired = |name: &str| {
        coverage
            .counts_by_operator
            .get(name)
            .is_some_and(|counts| counts.evaluations > 0)
    };
    let mut census = ExclusivityActionCensus {
        total: 0,
        neither: 0,
        both: 0,
    };
    for pair in baseline
        .iter()
        .filter(|pair| pair.machine == schema.machine.as_str())
    {
        census.total += 1;
        let first = fired(&pair.first);
        let second = fired(&pair.second);
        if !first && !second {
            census.neither += 1;
        }
        if first && second {
            census.both += 1;
        }
    }
    census
}

fn check_exclusivity_action_ratchet(
    schema: &MachineSchema,
    profile: VerifyProfile,
    census: &ExclusivityActionCensus,
) -> Result<()> {
    // Ci now requires at least one firing arm in every Meerkat pair. Only the
    // measured profile changed. Larger Deep domains do not guarantee the
    // checked successors provided by the supplemental Ci witnesses.
    let ceiling = match (profile, schema.machine.as_str()) {
        (VerifyProfile::Deep, "MeerkatMachine") => 12,
        (_, "MobMachine") => 2,
        _ => 0,
    };
    if census.neither > ceiling {
        bail!(
            "unresolved pairs with neither checked action firing increased: {} > {ceiling}",
            census.neither
        );
    }
    Ok(())
}

/// Only generated-state counts from the companion's checked actions count
/// toward transition coverage; inner guard evaluations are not action hits.
fn credit_machine_exclusivity_coverage(
    schema: &impl ExclusivityProjection,
    coverage: &mut TlcCoverageSummary,
) -> Result<()> {
    for (transition, wrapper) in machine_exclusivity_transition_names(schema)? {
        let counts = coverage.counts_by_operator.remove(&wrapper);
        coverage.counts_by_operator.remove(&transition);
        if let Some(counts) = counts {
            coverage.counts_by_operator.insert(transition, counts);
        }
    }
    Ok(())
}

pub fn ensure_machine_transition_coverage(
    schema: &MachineSchema,
    coverage: &TlcCoverageSummary,
) -> Result<()> {
    let zero_hit = schema
        .transitions
        .iter()
        .filter_map(|transition| {
            let evaluations = coverage
                .counts_by_operator
                .get(transition.name.as_str())
                .map(|counts| counts.evaluations)
                .unwrap_or(0);
            (evaluations == 0).then(|| transition.name.as_str().to_owned())
        })
        .collect::<Vec<_>>();

    if zero_hit.is_empty() {
        return Ok(());
    }

    bail!(
        "TLC coverage for {} left zero-generated-state transitions:\n{}",
        schema.machine,
        zero_hit
            .into_iter()
            .map(|name| format!("- {name}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Declared composition routes that never fired: no TLC coverage hit in
/// `coverage` and not declared by a witness whose completion TLC proved.
pub fn zero_hit_composition_routes(
    schema: &CompositionSchema,
    coverage: &TlcCoverageSummary,
    witness_covered_routes: &BTreeSet<String>,
) -> Vec<String> {
    schema
        .routes
        .iter()
        .filter_map(|route| {
            let operator = composition_route_coverage_operator_name(&route.name);
            let evaluations = coverage
                .counts_by_operator
                .get(&operator)
                .map(|counts| counts.evaluations)
                .unwrap_or(0);
            (evaluations == 0 && !witness_covered_routes.contains(route.name.as_str()))
                .then(|| route.name.as_str().to_owned())
        })
        .collect()
}

/// Every declared composition route must fire: a TLC coverage hit, or a
/// witness whose completion TLC proved declares it. Fails closed, naming every
/// route that never fired.
pub fn ensure_composition_routes_fired(
    schema: &CompositionSchema,
    coverage: &TlcCoverageSummary,
    witness_covered_routes: &BTreeSet<String>,
) -> Result<()> {
    let never_fired = zero_hit_composition_routes(schema, coverage, witness_covered_routes);
    if never_fired.is_empty() {
        return Ok(());
    }
    bail!(
        "composition {} has {} of {} declared route(s) that no TLC coverage hit or \
         completed witness exercised:\n{}",
        schema.name,
        never_fired.len(),
        schema.routes.len(),
        never_fired
            .iter()
            .map(|route| format!("- {route}"))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// A composition must have positive TLC coverage from some source: a
/// scripted witness whose completion TLC proved, or a main sweep that explores
/// past its initial state. Compositions move only on queued inputs, so a main
/// sweep that stays at its initial state and no completing witness means TLC
/// checked nothing in the composition. `main_distinct_states` is `None` when
/// the main sweep was skipped or reported no state count.
pub fn ensure_composition_positive_coverage(
    composition: &str,
    main_distinct_states: Option<u64>,
    completed_witnesses: usize,
) -> Result<()> {
    if completed_witnesses > 0 || main_distinct_states.is_some_and(|states| states > 1) {
        return Ok(());
    }
    let main = match main_distinct_states {
        Some(states) => format!("its main sweep reaches only {states} distinct state(s)"),
        None => "its main sweep is skipped".to_owned(),
    };
    bail!(
        "composition {composition} has no positive TLC coverage: {main} and it has no \
         completing witness, so TLC checks nothing in it; add a scripted witness that \
         drives its machines"
    )
}

/// The final `N distinct states found` count of a TLC run, if it reported one.
pub fn parse_tlc_distinct_states(output: &str) -> Option<u64> {
    output.lines().rev().find_map(|line| {
        let (count, _) = line.split_once(" distinct states found")?;
        count
            .rsplit(", ")
            .next()?
            .trim()
            .replace(',', "")
            .parse()
            .ok()
    })
}

pub fn ensure_composition_coverage(
    schema: &CompositionSchema,
    coverage: &TlcCoverageSummary,
    witness_covered_routes: &BTreeSet<String>,
    witness_covered_scheduler_rules: &BTreeSet<String>,
) -> Result<()> {
    let zero_hit_routes = zero_hit_composition_routes(schema, coverage, witness_covered_routes);

    if !zero_hit_routes.is_empty() {
        bail!(
            "deep TLC coverage for composition {} left zero-hit routes:\n{}",
            schema.name,
            zero_hit_routes
                .into_iter()
                .map(|name| format!("- {name}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }

    let zero_hit_scheduler_rules = schema
        .scheduler_rules
        .iter()
        .filter_map(|rule| {
            let operator = composition_scheduler_coverage_operator_name(rule);
            let evaluations = coverage
                .counts_by_operator
                .get(&operator)
                .map(|counts| counts.evaluations)
                .unwrap_or(0);
            (evaluations == 0 && !witness_covered_scheduler_rules.contains(&operator))
                .then(|| format!("{rule:?}"))
        })
        .collect::<Vec<_>>();

    if zero_hit_scheduler_rules.is_empty() {
        Ok(())
    } else {
        bail!(
            "deep TLC coverage for composition {} left zero-hit scheduler rules:\n{}",
            schema.name,
            zero_hit_scheduler_rules
                .into_iter()
                .map(|rule| format!("- {rule}"))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }
}

pub fn parse_tlc_coverage(output: &str) -> TlcCoverageSummary {
    let mut summary = TlcCoverageSummary::default();

    for line in output.lines() {
        if let Some((operator, counts)) = parse_tlc_coverage_line(line) {
            summary
                .counts_by_operator
                .entry(operator)
                .and_modify(|existing| {
                    existing.truth_hits = existing.truth_hits.max(counts.truth_hits);
                    existing.evaluations = existing.evaluations.max(counts.evaluations);
                })
                .or_insert(counts);
        }
    }

    summary
}

/// Parse TLC coverage and also credit the actions TLC could not name.
///
/// TLC names a Next disjunct after its operator only when it can split the
/// disjunct at startup. A disjunct quantified over a state-dependent set, such
/// as `\E expected_revision \in {revision} : PauseActive(..)`, is reported as
/// `<Next line .. (L C L C)>: distinct:generated` instead. Those counts are
/// credited to every operator called on model line `L`, so a transition that
/// fires is not reported as zero-hit merely because of how TLC labeled it.
pub fn parse_tlc_coverage_with_model(output: &str, model: &str) -> TlcCoverageSummary {
    let mut summary = parse_tlc_coverage(output);
    let model_lines = model.lines().collect::<Vec<_>>();
    for line in output.lines() {
        let Some((disjunct_line, counts)) = parse_tlc_disjunct_coverage_line(line) else {
            continue;
        };
        let Some(source) = disjunct_line
            .checked_sub(1)
            .and_then(|index| model_lines.get(index))
        else {
            continue;
        };
        for operator in called_operator_names(source) {
            summary
                .counts_by_operator
                .entry(operator)
                .and_modify(|existing| {
                    existing.truth_hits = existing.truth_hits.max(counts.truth_hits);
                    existing.evaluations = existing.evaluations.max(counts.evaluations);
                })
                .or_insert(counts);
        }
    }
    summary
}

/// `<Next line 202, col 1 to line 202, col 4 of module model (203 8 203 127)>: 4:148`
/// yields `(203, counts)`: the model line of the disjunct and its counts.
pub fn parse_tlc_disjunct_coverage_line(line: &str) -> Option<(usize, TlcCoverageCounts)> {
    let line = line.trim();
    if !line.starts_with('<') {
        return None;
    }
    let location = line.split(" of module ").nth(1)?;
    let span = location.split('(').nth(1)?.split(')').next()?;
    let disjunct_line = span.split_whitespace().next()?.parse::<usize>().ok()?;
    let (_, counts) = parse_tlc_coverage_line(line)?;
    Some((disjunct_line, counts))
}

/// Identifiers immediately followed by `(` on one model line, in order.
fn called_operator_names(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut names = Vec::new();
    let mut start = None;
    for (index, &byte) in bytes.iter().enumerate() {
        let ident = byte.is_ascii_alphanumeric() || byte == b'_';
        match (ident, start) {
            (true, None) => start = Some(index),
            (false, Some(begin)) => {
                if byte == b'(' && !bytes[begin].is_ascii_digit() {
                    names.push(source[begin..index].to_owned());
                }
                start = None;
            }
            _ => {}
        }
    }
    names
}

pub fn parse_tlc_coverage_line(line: &str) -> Option<(String, TlcCoverageCounts)> {
    let line = line.trim();
    if !line.starts_with('<') {
        return None;
    }

    let name_end = line.find(" line ")?;
    let operator = line.get(1..name_end)?.trim().to_string();
    let counts = line.split(">: ").nth(1)?;
    let mut parts = counts.split(':');
    let truth_hits = parts.next()?.trim().parse::<u64>().ok()?;
    let evaluations = parts.next()?.trim().parse::<u64>().ok()?;
    Some((
        operator,
        TlcCoverageCounts {
            truth_hits,
            evaluations,
        },
    ))
}

/// The test features of `meerkat-machine-kernels` (the list of its
/// `[package.metadata.meerkat.standalone-tests]`). No dev-dependency turns
/// them on, and the crate's library tests stop on its test-feature canary
/// without them. `cargo_backed_steps_pass_each_packages_test_features` holds
/// this list to the manifest.
const KERNEL_TEST_FEATURES: &[&str] = &[
    "test-oracle",
    "transition-exclusivity-checks",
    "typed-records",
];

fn run_generated_kernel_tests(root: &Path) -> Result<()> {
    let mut cmd = repo_cargo_command(root);
    cmd.arg("test")
        .arg("-p")
        .arg("meerkat-machine-kernels")
        .arg("--features")
        .arg(KERNEL_TEST_FEATURES.join(","))
        .arg("--lib")
        .arg("--")
        .arg("--test-threads=1")
        .current_dir(root);

    let status = cmd.status().context("run generated machine kernel tests")?;
    if !status.success() {
        bail!("generated machine kernel tests failed");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OwnerTestSpec {
    package: &'static str,
    target: &'static str,
    filter: &'static str,
    /// The package's test features (scripts/ci-products.mjs testFeaturesOf):
    /// no dev-dependency turns them on, and its lib test stops on the
    /// test-feature canary without them.
    features: &'static [&'static str],
}

fn owner_test_specs_for_machine(slug: &str) -> &'static [OwnerTestSpec] {
    const MEERKAT: &[OwnerTestSpec] = &[
        OwnerTestSpec {
            package: "meerkat-integration-tests",
            features: &[],
            target: "session_turn_admission_kernel",
            filter: "session_turn_admission_kernel_attached_state_reached",
        },
        OwnerTestSpec {
            package: "meerkat-integration-tests",
            features: &[],
            target: "session_turn_admission_kernel",
            filter: "session_turn_admission_kernel_interrupt_allowed_while_attached",
        },
        OwnerTestSpec {
            package: "meerkat-integration-tests",
            features: &[],
            target: "session_tool_visibility_kernel",
            filter: "session_tool_visibility_kernel_publishes_committed_set_from_attached",
        },
        OwnerTestSpec {
            package: "meerkat-integration-tests",
            features: &[],
            target: "session_tool_visibility_kernel",
            filter: "session_tool_visibility_kernel_accepts_deferred_request_without_phase_change",
        },
        OwnerTestSpec {
            package: "meerkat-integration-tests",
            features: &[],
            target: "session_tool_visibility_kernel",
            filter: "session_tool_visibility_kernel_deferred_request_leaves_active_state_untouched",
        },
    ];
    const MOB: &[OwnerTestSpec] = &[OwnerTestSpec {
        package: "meerkat-mob",
        features: &["transition-exclusivity-checks", "test-support"],
        target: "lib",
        filter: "runtime::tests::test_cancel_fallback_uses_direct_pending_to_terminal_cas_attempts",
    }];

    match slug {
        "meerkat_machine" => MEERKAT,
        "mob_machine" => MOB,
        _ => &[],
    }
}

/// What one owner test's run says about that test.
///
/// A listed owner test is required. `cargo test <name> -- --exact` succeeds
/// when no test has that name ("running 0 tests ... test result: ok. 0
/// passed"), so the process status alone cannot say that the test passed:
/// the test binary must also report a passed test. Under `--exact` only a
/// test of exactly the listed name can be that one. A failed process is a
/// failure whatever was printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnerTestOutcome {
    /// The process succeeded and its test binary reported a passed test.
    Passed,
    /// The process failed.
    Failed,
    /// The process succeeded and no test passed: the name selects nothing
    /// (the test was renamed or removed) or a test that did not run
    /// (ignored).
    SelectedNothing,
}

/// Reads the count from the test binary's `test result: ok. N passed; ...`
/// lines, which start a line of their own whatever a test wrote before them
/// (the `test <name> ... ok` line does not: a test that writes to the
/// process's stdout lands inside it).
fn owner_test_outcome(process_succeeded: bool, stdout: &str) -> OwnerTestOutcome {
    if !process_succeeded {
        return OwnerTestOutcome::Failed;
    }
    let passed: u64 = stdout
        .lines()
        .filter_map(|line| line.strip_prefix("test result: ok. "))
        .filter_map(|rest| rest.split_once(" passed;"))
        .filter_map(|(count, _)| count.parse::<u64>().ok())
        .sum();
    if passed > 0 {
        OwnerTestOutcome::Passed
    } else {
        OwnerTestOutcome::SelectedNothing
    }
}

/// Shows a test binary's lines as they come and keeps them in `kept`. A read
/// error ends the relay with the whole lines read before it shown and kept;
/// the reader is dropped on return, which closes the pipe it read.
fn relay_owner_test_output(mut reader: impl BufRead, kept: &mut String) -> std::io::Result<()> {
    let mut raw = Vec::new();
    loop {
        raw.clear();
        if reader.read_until(b'\n', &mut raw)? == 0 {
            return Ok(());
        }
        let line = String::from_utf8_lossy(&raw);
        print!("{line}");
        kept.push_str(&line);
    }
}

fn run_machine_owner_tests(root: &Path, machine: &MachineEntry) -> Result<()> {
    for spec in owner_test_specs_for_machine(&machine.slug) {
        println!(
            "owner-test: {} -> {}::{}/{}",
            machine.schema.machine, spec.package, spec.target, spec.filter
        );
        let mut cmd = repo_cargo_command(root);
        cmd.arg("test").arg("-p").arg(spec.package);
        if !spec.features.is_empty() {
            cmd.arg("--features").arg(spec.features.join(","));
        }
        cmd.arg(spec.filter);
        if spec.target == "lib" {
            cmd.arg("--lib");
        } else {
            cmd.arg("--test").arg(spec.target);
        }
        // `--color never`: the step counts the harness's plain result line
        // (owner_test_outcome). The harness colours only a terminal by
        // default and CARGO_TERM_COLOR does not reach it, but the step says
        // what it reads instead of relying on that.
        cmd.arg("--")
            .arg("--exact")
            .arg("--test-threads=1")
            .arg("--color")
            .arg("never")
            .current_dir(root)
            .stdout(Stdio::piped());

        let run_context = || {
            format!(
                "run owner test {}::{}/{}",
                spec.package, spec.target, spec.filter
            )
        };
        let mut child = cmd.spawn().with_context(run_context)?;
        // The test binary's lines are shown as they come and kept, so the
        // step can see whether a test passed.
        let mut stdout = String::new();
        let relayed = match child.stdout.take() {
            Some(pipe) => relay_owner_test_output(BufReader::new(pipe), &mut stdout),
            None => Ok(()),
        };
        // The child is waited for whatever the read said, so none is left
        // behind: after a read error the pipe is closed (the reader is gone),
        // and the child ends on its next write to it or on its own.
        let status = child.wait();
        relayed.with_context(|| {
            format!(
                "read the output of owner test {}::{}/{} for {}",
                spec.package, spec.target, spec.filter, machine.schema.machine
            )
        })?;
        let status = status.with_context(run_context)?;
        match owner_test_outcome(status.success(), &stdout) {
            OwnerTestOutcome::Passed => {}
            OwnerTestOutcome::Failed => bail!(
                "owner test failed for {}: {}::{}/{}",
                machine.schema.machine,
                spec.package,
                spec.target,
                spec.filter
            ),
            OwnerTestOutcome::SelectedNothing => bail!(
                "owner test selected no test for {}: {}::{}/{} (the test binary succeeded and \
                 reported no passed test; a renamed owner test is pointed at its present name, \
                 not dropped)",
                machine.schema.machine,
                spec.package,
                spec.target,
                spec.filter
            ),
        }
    }

    Ok(())
}

fn repo_cargo_command(root: &Path) -> Command {
    Command::new(root.join("scripts/repo-cargo"))
}

fn verification_metadir(slug: &str, profile: VerifyProfile) -> Result<PathBuf> {
    // Concurrent lane jobs of one composition can start in the same
    // millisecond of the same process, so a per-process sequence number keeps
    // each TLC run's metadir private (a shared one would be deleted under it).
    static NEXT_METADIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT_METADIR.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let metadir = env::temp_dir().join("meerkat-machine-verify").join(format!(
        "{slug}-{}-{}-{epoch_ms}-{sequence}",
        verify_profile_name(profile),
        std::process::id()
    ));
    if metadir.exists() {
        fs::remove_dir_all(&metadir)
            .with_context(|| format!("remove stale TLC metadir {}", metadir.display()))?;
    }
    Ok(metadir)
}

fn resolve_tlc_workers(explicit: Option<usize>) -> Result<usize> {
    if let Some(workers) = explicit {
        return Ok(workers.max(1));
    }

    if let Ok(value) = env::var("TLC_WORKERS") {
        let parsed = value
            .parse::<usize>()
            .with_context(|| format!("parse TLC_WORKERS={value}"))?;
        return Ok(parsed.max(1));
    }

    Ok(std::thread::available_parallelism()
        .map(std::num::NonZero::get)
        .unwrap_or(1)
        .max(1))
}

fn verify_profile_name(profile: VerifyProfile) -> &'static str {
    match profile {
        VerifyProfile::Ci => "ci",
        VerifyProfile::Deep => "deep",
    }
}

/// Launcher-level JVM options for the `tlc` child.
///
/// `JAVA_TOOL_OPTIONS` is read by the JVM once it exists, so its `-Xss` sizes
/// only the threads the JVM creates (TLC workers). The main thread, where TLC
/// parses the module and computes the initial states, is created by the
/// `java` launcher from its own option sources: the command line and
/// `JDK_JAVA_OPTIONS`. `tlc` is a `java -jar` wrapper, so the only way to give
/// that thread the deep stack the generated initial predicate needs is
/// `JDK_JAVA_OPTIONS`. Without it TLC reports a `StackOverflowError` while
/// "Computing initial states" no matter how large `-Xss` in
/// `JAVA_TOOL_OPTIONS` is.
///
/// The stack flag is taken from the merged `JAVA_TOOL_OPTIONS` so an explicit
/// caller `-Xss` governs both layers; an existing `JDK_JAVA_OPTIONS` `-Xss`
/// is preserved as-is.
fn merged_jdk_java_options(java_tool_options: &str) -> String {
    merge_jdk_java_options(
        &env::var("JDK_JAVA_OPTIONS").unwrap_or_default(),
        java_tool_options,
    )
}

fn merge_jdk_java_options(existing: &str, java_tool_options: &str) -> String {
    let mut flags = existing
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if !flags.iter().any(|flag| flag.starts_with("-Xss")) {
        let stack_size = java_tool_options
            .split_whitespace()
            .find(|flag| flag.starts_with("-Xss"))
            .unwrap_or("-Xss256m");
        flags.insert(0, stack_size.into());
    }
    flags.join(" ")
}

/// JVM options for one TLC child: the shared policy plus, for a concurrently
/// scheduled job, GC threads proportional to its workers and its heap share.
/// Explicit caller flags win.
fn job_java_tool_options(budget: &TlcRunBudget) -> String {
    let mut flags = merged_java_tool_options()
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if let Some(gc_threads) = budget.gc_threads
        && !flags
            .iter()
            .any(|flag| flag.starts_with("-XX:ParallelGCThreads="))
    {
        flags.push(format!("-XX:ParallelGCThreads={gc_threads}"));
        if !flags
            .iter()
            .any(|flag| flag.starts_with("-XX:ConcGCThreads="))
        {
            flags.push(format!("-XX:ConcGCThreads={}", gc_threads.div_ceil(4)));
        }
    }
    if let Some(heap_mb) = budget.heap_mb
        && !flags.iter().any(|flag| flag.starts_with("-Xmx"))
    {
        flags.push(format!("-Xmx{heap_mb}m"));
    }
    flags.join(" ")
}

fn merged_java_tool_options() -> String {
    let throughput_gc = "-XX:+UseParallelGC";
    let stack_size = "-Xss256m";
    let existing = env::var("JAVA_TOOL_OPTIONS").unwrap_or_default();
    let mut flags = existing
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();

    if !flags.iter().any(|flag| flag == throughput_gc) {
        flags.insert(0, throughput_gc.into());
    }
    if !flags.iter().any(|flag| flag.starts_with("-Xss")) {
        flags.insert(0, stack_size.into());
    }

    flags.join(" ")
}

fn write_generated(path: &Path, contents: &str) -> Result<()> {
    // Skips the write when the bytes already match, so an unchanged artifact
    // keeps its mtime and does not rebuild its crate (crate::generated_files).
    let contents = normalize_generated_contents(path, contents)?;
    crate::generated_files::write_if_changed(path, contents.as_bytes())?;
    Ok(())
}

fn compare_generated(path: &Path, expected: &str, mismatches: &mut Vec<String>) -> Result<()> {
    let expected = normalize_generated_contents(path, expected)?;
    match fs::read_to_string(path) {
        Ok(actual) if actual == expected => Ok(()),
        Ok(_) => {
            mismatches.push(format!("stale generated artifact {}", path.display()));
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            mismatches.push(format!("missing generated artifact {}", path.display()));
            Ok(())
        }
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn normalize_generated_contents(path: &Path, contents: &str) -> Result<String> {
    if path.extension().is_some_and(|ext| ext == "rs") {
        rustfmt_source(contents)
    } else {
        Ok(contents.to_owned())
    }
}

fn rustfmt_source(source: &str) -> Result<String> {
    let rustfmt = std::env::var_os("RUSTFMT").unwrap_or_else(|| "rustfmt".into());
    let mut child = Command::new(rustfmt)
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn rustfmt for machine codegen")?;

    let mut stdin = child
        .stdin
        .take()
        .context("open rustfmt stdin for machine codegen")?;
    let write_result = stdin.write_all(source.as_bytes());
    drop(stdin);

    let output = child
        .wait_with_output()
        .context("wait for rustfmt during machine codegen")?;
    if let Err(error) = write_result {
        // A rustfmt that exits before reading (a rustup proxy without the
        // component, a binary missing its libraries) surfaces here as a
        // broken pipe; its own stderr is the only clue, so carry it.
        bail!(
            "write generated machine source to rustfmt: {error}; rustfmt exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    if !output.status.success() {
        bail!(
            "rustfmt failed for generated machine code: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    String::from_utf8(output.stdout).context("decode rustfmt output as utf-8")
}

fn collect_legacy_authority_mismatch(path: &Path, mismatches: &mut Vec<String>) {
    if path.exists() {
        mismatches.push(format!(
            "legacy parallel authority artifact must be removed {}",
            path.display()
        ));
    }
}

fn remove_legacy_authority_path(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)
            .with_context(|| format!("remove legacy authority artifact {}", path.display()))?;
    }
    if let Some(parent) = path.parent() {
        remove_dir_if_empty(parent)?;
    }
    Ok(())
}

fn remove_dir_if_empty(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if fs::read_dir(path)
        .with_context(|| format!("read {}", path.display()))?
        .next()
        .is_none()
    {
        fs::remove_dir(path).with_context(|| format!("remove empty dir {}", path.display()))?;
    }
    Ok(())
}

pub fn repo_root() -> Result<PathBuf> {
    if let Some(root) = bazel_runfiles_workspace_root() {
        return Ok(root);
    }
    if let Some(root) = std::env::var_os("MEERKAT_MACHINE_ROOT") {
        return Ok(PathBuf::from(root));
    }
    if let Some(root) = std::env::var_os("MEERKAT_WORKSPACE_ROOT") {
        return Ok(PathBuf::from(root));
    }
    if let Ok(root) = std::env::current_dir()
        && root.join("Cargo.toml").is_file()
    {
        return Ok(root);
    }

    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("failed to resolve repo root from xtask manifest dir"))
}

fn bazel_runfiles_workspace_root() -> Option<PathBuf> {
    let workspace = std::env::var("TEST_WORKSPACE").ok()?;
    for base in [
        std::env::var_os("TEST_SRCDIR"),
        std::env::var_os("RUNFILES_DIR"),
    ] {
        let Some(base) = base else {
            continue;
        };
        let candidate = PathBuf::from(base).join(&workspace);
        if candidate.join("Cargo.toml").exists() {
            return Some(candidate);
        }
    }
    None
}

fn machine_authority_path(root: &Path, slug: &str) -> PathBuf {
    root.join("specs")
        .join("machines")
        .join(slug)
        .join("generated")
        .join("authority.tla")
}

fn composition_authority_path(root: &Path, slug: &str) -> PathBuf {
    root.join("specs")
        .join("compositions")
        .join(slug)
        .join("generated")
        .join("authority.tla")
}

pub fn machine_model_path(root: &Path, slug: &str) -> PathBuf {
    machine_dir(root, slug).join("model.tla")
}

pub fn machine_ci_path(root: &Path, slug: &str) -> PathBuf {
    machine_dir(root, slug).join("ci.cfg")
}

pub fn machine_deep_path(root: &Path, slug: &str) -> PathBuf {
    machine_dir(root, slug).join("deep.cfg")
}

pub fn machine_contract_path(root: &Path, slug: &str) -> PathBuf {
    machine_dir(root, slug).join("contract.md")
}

fn machine_dir(root: &Path, slug: &str) -> PathBuf {
    root.join("specs").join("machines").join(slug)
}

pub fn composition_model_path(root: &Path, slug: &str) -> PathBuf {
    composition_dir(root, slug).join("model.tla")
}

pub fn composition_ci_path(root: &Path, slug: &str) -> PathBuf {
    composition_dir(root, slug).join("ci.cfg")
}

pub fn composition_deep_path(root: &Path, slug: &str) -> PathBuf {
    composition_dir(root, slug).join("deep.cfg")
}

pub fn composition_witness_path(root: &Path, slug: &str, witness: &str) -> PathBuf {
    composition_dir(root, slug).join(composition_witness_cfg_name(witness))
}

pub fn composition_contract_path(root: &Path, slug: &str) -> PathBuf {
    composition_dir(root, slug).join("contract.md")
}

fn composition_driver_path(root: &Path, schema: &CompositionSchema) -> Result<PathBuf> {
    let driver = schema.driver.as_ref().ok_or_else(|| {
        anyhow!(
            "composition {} has no generated driver binding",
            schema.name
        )
    })?;
    Ok(root.join(&driver.rust.module_path))
}

fn composition_dir(root: &Path, slug: &str) -> PathBuf {
    root.join("specs").join("compositions").join(slug)
}

pub fn machine_mapping_path(root: &Path, slug: &str) -> PathBuf {
    root.join("specs")
        .join("machines")
        .join(slug)
        .join("mapping.md")
}

fn generated_kernel_root(root: &Path) -> PathBuf {
    root.join("crates")
        .join("meerkat-machine-kernels")
        .join("src")
        .join("generated")
}

pub fn generated_kernel_module_path(root: &Path, slug: &str) -> PathBuf {
    generated_kernel_root(root).join(format!("{slug}.rs"))
}

pub fn generated_kernel_mod_path(root: &Path) -> PathBuf {
    generated_kernel_root(root).join("mod.rs")
}

pub fn composition_mapping_path(root: &Path, slug: &str) -> PathBuf {
    root.join("specs")
        .join("compositions")
        .join(slug)
        .join("mapping.md")
}

fn expected_mapping_document(path: &Path, title: &str, generated: &str) -> Result<String> {
    let existing = fs::read_to_string(path).ok();
    Ok(merge_mapping_document(
        existing.as_deref(),
        title,
        generated,
    ))
}

fn generated_kernel_export_schemas(registry: &CanonicalRegistry) -> Vec<MachineSchema> {
    registry.machines.clone()
}

fn compat_generated_kernel_schemas() -> Vec<MachineSchema> {
    Vec::new()
}

fn expected_generated_kernel_modules(registry: &CanonicalRegistry) -> BTreeSet<String> {
    registry
        .machines
        .iter()
        .map(|schema| generated_kernel_module_slug(&schema.machine))
        .chain(
            registry
                .typed_catalog
                .machines()
                .iter()
                .filter_map(typed_projections::kernel_module)
                .map(str::to_owned),
        )
        .collect::<BTreeSet<_>>()
}

fn mob_generated_machine_module_path(root: &Path, slug: &str) -> PathBuf {
    root.join(format!("crates/meerkat-mob/src/generated/{slug}.rs"))
}

fn prune_stale_generated_kernel_modules(root: &Path, registry: &CanonicalRegistry) -> Result<()> {
    let generated_mod = generated_kernel_mod_path(root);
    let generated_dir = generated_mod
        .parent()
        .context("generated kernel mod parent")?;
    if !generated_dir.exists() {
        return Ok(());
    }

    let expected = expected_generated_kernel_modules(registry);
    for entry in
        fs::read_dir(generated_dir).with_context(|| format!("read {}", generated_dir.display()))?
    {
        let entry = entry
            .with_context(|| format!("scan generated kernel dir {}", generated_dir.display()))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some("mod.rs") {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if expected.contains(stem) {
            continue;
        }
        fs::remove_file(&path)
            .with_context(|| format!("remove stale generated kernel module {}", path.display()))?;
    }

    Ok(())
}

pub fn collect_stale_cfg_mismatches(root: &Path) -> Result<Vec<String>> {
    let registry = CanonicalRegistry::load();
    let mut mismatches = Vec::new();

    let valid_machine_cfgs: BTreeSet<&str> = [
        "ci.cfg",
        "deep.cfg",
        "audit.cfg",
        "exclusivity-ci.cfg",
        "exclusivity-deep.cfg",
    ]
    .iter()
    .copied()
    .collect();
    let specs_machine_root = root.join("specs/machines");
    if specs_machine_root.exists() {
        for machine in &registry.machines {
            let slug = machine_slug(&machine.machine);
            let machine_dir = specs_machine_root.join(&slug);
            if !machine_dir.exists() {
                continue;
            }
            for entry in fs::read_dir(&machine_dir)
                .with_context(|| format!("read {}", machine_dir.display()))?
            {
                let entry = entry.with_context(|| format!("iterate {}", machine_dir.display()))?;
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("cfg") {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !valid_machine_cfgs.contains(name) {
                    mismatches.push(format!("stale cfg {}", path.display()));
                }
            }
        }
    }

    let specs_composition_root = root.join("specs/compositions");
    if specs_composition_root.exists() {
        for composition in &registry.compositions {
            let slug = composition_slug(&composition.name);
            let comp_dir = specs_composition_root.join(&slug);
            if !comp_dir.exists() {
                continue;
            }
            let mut valid_comp_cfgs: BTreeSet<String> = BTreeSet::new();
            valid_comp_cfgs.insert("ci.cfg".into());
            valid_comp_cfgs.insert("deep.cfg".into());
            valid_comp_cfgs.insert("audit.cfg".into());
            for witness in &composition.witnesses {
                valid_comp_cfgs.insert(composition_witness_cfg_name(&witness.name));
            }
            for entry in
                fs::read_dir(&comp_dir).with_context(|| format!("read {}", comp_dir.display()))?
            {
                let entry = entry.with_context(|| format!("iterate {}", comp_dir.display()))?;
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("cfg") {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !valid_comp_cfgs.contains(name) {
                    mismatches.push(format!("stale cfg {}", path.display()));
                }
            }
        }
    }

    Ok(mismatches)
}

#[derive(Debug)]
struct HopcroftTarget<'a> {
    kind: &'static str,
    display_name: &'a str,
    slug: &'a str,
    dir: &'a Path,
    machine_schema: Option<&'a MachineSchema>,
}

#[derive(Debug, Serialize)]
struct HopcroftRunSummary {
    observation: HopcroftObservation,
    profile: String,
    items: Vec<HopcroftSummary>,
}

#[derive(Debug, Serialize)]
struct HopcroftSummary {
    kind: String,
    name: String,
    slug: String,
    observation: HopcroftObservation,
    reachable_states: usize,
    edge_count: usize,
    quotient_states: usize,
    reduction_states: usize,
    reduction_percent: f64,
    initial_blocks: Vec<usize>,
    mixed_phase_blocks: Vec<HopcroftBlockSummary>,
    mixed_phase_pairs: Vec<HopcroftPhasePairSummary>,
    field_audit: Option<HopcroftFieldAuditSummary>,
    largest_mixed_phase_block_field_projection: Option<HopcroftBlockFieldProjectionSummary>,
    largest_blocks: Vec<HopcroftBlockSummary>,
    tlc: TlcGraphStats,
}

#[derive(Debug, Serialize)]
struct HopcroftBlockSummary {
    block: usize,
    size: usize,
    phases: BTreeMap<String, usize>,
    representative_state_id: String,
    representative_phase: Option<String>,
    outgoing: BTreeMap<String, Vec<usize>>,
}

#[derive(Debug, Serialize)]
struct HopcroftPhasePairSummary {
    left_phase: String,
    right_phase: String,
    blocks: Vec<usize>,
    total_block_members: usize,
    field_difference_counts: Vec<HopcroftFieldDifferenceCount>,
    schema_input_counts: HopcroftSchemaInputCounts,
    schema_input_rows: Vec<HopcroftSchemaInputRow>,
    sample_block_witnesses: Vec<HopcroftStatePairWitness>,
}

#[derive(Debug, Serialize)]
struct HopcroftFieldAuditSummary {
    field_count: usize,
    fields: Vec<HopcroftFieldImpactSummary>,
}

#[derive(Debug, Serialize)]
struct HopcroftFieldImpactSummary {
    field: String,
    only_quotient_states: usize,
    only_reduction_states: usize,
    only_reduction_percent: f64,
    all_except_quotient_states: usize,
    all_except_reduction_states: usize,
    all_except_reduction_percent: f64,
    all_except_collapsed_states: usize,
}

#[derive(Debug, Serialize)]
struct HopcroftBlockFieldProjectionSummary {
    block: usize,
    size: usize,
    phases: BTreeMap<String, usize>,
    field_count: usize,
    distinct_tuples: usize,
    phase_overlay_tuple_count: usize,
    max_phases_per_tuple: usize,
    fields: Vec<HopcroftBlockFieldProjectionFieldSummary>,
}

#[derive(Debug, Serialize)]
struct HopcroftBlockFieldProjectionFieldSummary {
    field: String,
    distinct_values: usize,
    largest_bucket_size: usize,
    largest_bucket_percent: f64,
    omitted_value_count: usize,
    top_values: Vec<HopcroftBlockFieldValueSummary>,
}

#[derive(Debug, Serialize)]
struct HopcroftBlockFieldValueSummary {
    value: String,
    count: usize,
    phases: BTreeMap<String, usize>,
}

#[derive(Debug, Serialize)]
struct HopcroftFieldDifferenceCount {
    field: String,
    differing_blocks: usize,
    equal_blocks: usize,
}

#[derive(Debug, Default, Serialize)]
struct HopcroftSchemaInputCounts {
    same_surface: usize,
    different_surface: usize,
    left_only: usize,
    right_only: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum HopcroftSchemaInputClassification {
    SameSurface,
    DifferentSurface,
    LeftOnly,
    RightOnly,
}

#[derive(Debug, Serialize)]
struct HopcroftSchemaInputRow {
    input_variant: String,
    classification: HopcroftSchemaInputClassification,
    left: Vec<HopcroftSchemaTransitionSummary>,
    right: Vec<HopcroftSchemaTransitionSummary>,
}

#[derive(Debug, Serialize)]
struct HopcroftSchemaTransitionSummary {
    transition: String,
    to_phase: String,
    binding_names: Vec<String>,
    guard_names: Vec<String>,
    update_count: usize,
    effect_variants: Vec<String>,
}

#[derive(Debug, Serialize)]
struct HopcroftStatePairWitness {
    block: usize,
    left_state_id: String,
    right_state_id: String,
    shared_input_witnesses: BTreeMap<String, Vec<String>>,
    differing_fields: BTreeMap<String, HopcroftFieldPairValues>,
}

#[derive(Debug, Serialize)]
struct HopcroftFieldPairValues {
    left_value: String,
    right_value: String,
}

#[derive(Debug, Default, Serialize)]
struct TlcGraphStats {
    generated_states: Option<u64>,
    distinct_states: Option<u64>,
    depth: Option<u64>,
}

#[derive(Debug)]
struct TlcDotGraph {
    states: Vec<TlcDotState>,
    edges: Vec<TlcDotEdge>,
    outgoing: Vec<Vec<usize>>,
    initial_states: Vec<usize>,
}

#[derive(Debug)]
struct TlcDotState {
    id: String,
    phase: Option<String>,
    snapshot_fields: BTreeMap<String, String>,
    is_initial: bool,
}

#[derive(Debug)]
struct TlcDotEdge {
    to: usize,
    label: String,
}

#[derive(Debug)]
struct TlcDotDump {
    dot: String,
    tlc_output: String,
}

#[derive(Debug)]
struct HopcroftQuotient {
    partition_by_state: Vec<usize>,
    blocks: Vec<Vec<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HopcroftObservationSpec {
    Builtin(HopcroftObservation),
    Fields(BTreeSet<String>),
    AllExceptFields(BTreeSet<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct HopcroftStateSignature {
    observation: String,
    outgoing: Vec<(String, Vec<usize>)>,
}

#[derive(Debug, Default)]
struct HopcroftPhasePairAccumulator {
    blocks: BTreeSet<usize>,
    total_block_members: usize,
    witness_pairs: Vec<HopcroftWitnessPair>,
}

#[derive(Debug, Clone, Copy)]
struct HopcroftWitnessPair {
    block: usize,
    left_state_idx: usize,
    right_state_idx: usize,
}

#[allow(clippy::too_many_arguments)]
fn run_hopcroft_for_target(
    root: &Path,
    target: HopcroftTarget<'_>,
    profile: VerifyProfile,
    workers: usize,
    observation: HopcroftObservation,
    audit_map: bool,
    reuse_existing_dump: bool,
    artifact_dir: Option<&Path>,
) -> Result<HopcroftSummary> {
    let artifact_dir = artifact_dir.map(|path| {
        fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))?;
        Ok::<&Path, anyhow::Error>(path)
    });
    let artifact_dir = artifact_dir.transpose()?;

    let dump = dump_tlc_dot_for_target(
        root,
        &target,
        profile,
        workers,
        artifact_dir,
        reuse_existing_dump,
    )?;
    let graph = parse_tlc_dot_graph(&dump.dot)
        .with_context(|| format!("parse TLC DOT dump for {}", target.display_name))?;
    let quotient = hopcroft_partition_refinement(&graph, observation);
    let summary = summarize_hopcroft_target(
        target,
        observation,
        audit_map,
        &graph,
        &quotient,
        &dump.tlc_output,
    );

    print_hopcroft_summary(&summary);

    if let Some(artifact_dir) = artifact_dir {
        let summary_path = artifact_dir.join("summary.json");
        fs::write(
            &summary_path,
            serde_json::to_vec_pretty(&summary).context("serialize hopcroft item summary")?,
        )
        .with_context(|| format!("write {}", summary_path.display()))?;
        println!("  wrote {}", summary_path.display());
    }

    Ok(summary)
}

fn dump_tlc_dot_for_target(
    root: &Path,
    target: &HopcroftTarget<'_>,
    profile: VerifyProfile,
    workers: usize,
    artifact_dir: Option<&Path>,
    reuse_existing_dump: bool,
) -> Result<TlcDotDump> {
    let config_name = match profile {
        VerifyProfile::Ci => "ci.cfg",
        VerifyProfile::Deep => "deep.cfg",
    };
    let model = target.dir.join("model.tla");
    let config = target.dir.join(config_name);
    if !model.exists() || !config.exists() {
        bail!(
            "missing checked-in model/config for {} at {} / {}",
            target.display_name,
            model.display(),
            config.display()
        );
    }

    let metadir = verification_metadir(&format!("{}-hopcroft", target.slug), profile)?;
    fs::create_dir_all(&metadir)
        .with_context(|| format!("create TLC metadir {}", metadir.display()))?;

    let owned_artifact_dir = artifact_dir.is_none().then(|| {
        env::temp_dir()
            .join("meerkat-machine-hopcroft")
            .join(format!(
                "{}-{}-{}",
                target.slug,
                verify_profile_name(profile),
                std::process::id()
            ))
    });
    let artifact_dir = match artifact_dir {
        Some(path) => path,
        None => owned_artifact_dir
            .as_deref()
            .context("expected temp hopcroft artifact dir to be created")?,
    };
    fs::create_dir_all(artifact_dir)
        .with_context(|| format!("create artifact dir {}", artifact_dir.display()))?;

    let dump_path = artifact_dir.join("graph.dot");
    let log_path = artifact_dir.join("tlc.log");

    if reuse_existing_dump {
        let dot = fs::read_to_string(&dump_path).with_context(|| {
            format!(
                "read existing TLC DOT dump for {} from {}",
                target.display_name,
                dump_path.display()
            )
        })?;
        let tlc_output = fs::read_to_string(&log_path).unwrap_or_default();
        return Ok(TlcDotDump { dot, tlc_output });
    }

    let mut cmd = Command::new("tlc");
    cmd.arg("-workers")
        .arg(workers.to_string())
        .arg("-dump")
        // Plain DOT already carries the state labels we parse for observation
        // and field-audit work. Adding `snapshot` causes the Meerkat export to
        // stall after writing a partial graph on the truthful 59k-state model.
        .arg("dot,actionlabels")
        .arg(&dump_path)
        .arg("-metadir")
        .arg(&metadir)
        .arg("-config")
        .arg(&config)
        .arg(&model)
        .current_dir(root)
        .env("JAVA_TOOL_OPTIONS", merged_java_tool_options())
        .env(
            "JDK_JAVA_OPTIONS",
            merged_jdk_java_options(&merged_java_tool_options()),
        );

    let output = cmd
        .output()
        .with_context(|| format!("run tlc hopcroft dump for {}", target.display_name))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}\n{stderr}");
    fs::write(&log_path, &combined).with_context(|| format!("write {}", log_path.display()))?;

    if let Err(err) = fs::remove_dir_all(&metadir) {
        eprintln!(
            "warning: failed to remove TLC metadir {}: {err:#}",
            metadir.display()
        );
    }

    if !tlc_run_succeeded(&output.status) {
        bail!("tlc hopcroft dump failed for {}", target.display_name);
    }

    let dot = fs::read_to_string(&dump_path)
        .with_context(|| format!("read TLC DOT dump {}", dump_path.display()))?;

    if owned_artifact_dir.is_some()
        && let Err(err) = fs::remove_dir_all(artifact_dir)
    {
        eprintln!(
            "warning: failed to clean hopcroft temp artifacts {}: {err:#}",
            artifact_dir.display()
        );
    }

    Ok(TlcDotDump {
        dot,
        tlc_output: combined,
    })
}

fn parse_tlc_dot_graph(contents: &str) -> Result<TlcDotGraph> {
    let mut nodes = BTreeMap::<String, TlcDotState>::new();
    let mut edges = Vec::<(String, String, String)>::new();

    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty()
            || line == "{"
            || line == "}"
            || line.starts_with("strict digraph")
            || line.starts_with("subgraph")
            || line.starts_with("nodesep=")
            || line.starts_with("color=")
            || line.starts_with("{rank")
        {
            continue;
        }

        if let Some((from, to, label)) = parse_tlc_dot_edge_line(line)? {
            edges.push((from, to, label));
            continue;
        }

        if let Some(state) = parse_tlc_dot_node_line(line)? {
            nodes.insert(state.id.clone(), state);
        }
    }

    if nodes.is_empty() {
        bail!("no TLC graph nodes found in DOT dump");
    }

    let mut states = nodes.into_values().collect::<Vec<_>>();
    states.sort_by(|left, right| left.id.cmp(&right.id));

    let id_to_index = states
        .iter()
        .enumerate()
        .map(|(idx, state)| (state.id.clone(), idx))
        .collect::<BTreeMap<_, _>>();

    let mut parsed_edges = Vec::new();
    let mut outgoing = vec![Vec::new(); states.len()];
    for (from, to, label) in edges {
        let Some(&from_idx) = id_to_index.get(&from) else {
            bail!("DOT edge references unknown source node {from}");
        };
        let Some(&to_idx) = id_to_index.get(&to) else {
            bail!("DOT edge references unknown target node {to}");
        };
        outgoing[from_idx].push(parsed_edges.len());
        parsed_edges.push(TlcDotEdge { to: to_idx, label });
    }

    let initial_states = states
        .iter()
        .enumerate()
        .filter_map(|(idx, state)| state.is_initial.then_some(idx))
        .collect::<Vec<_>>();

    Ok(TlcDotGraph {
        states,
        edges: parsed_edges,
        outgoing,
        initial_states,
    })
}

fn parse_tlc_dot_node_line(line: &str) -> Result<Option<TlcDotState>> {
    let Some(bracket_start) = line.find('[') else {
        return Ok(None);
    };
    let Some(bracket_end) = line.rfind(']') else {
        return Ok(None);
    };

    let id = line[..bracket_start]
        .trim()
        .trim_end_matches(';')
        .to_owned();
    if id.is_empty() {
        return Ok(None);
    }
    let attrs = &line[(bracket_start + 1)..bracket_end];
    let label = parse_tlc_dot_attribute(attrs, "label").unwrap_or_default();
    let snapshot_fields = parse_snapshot_fields(&label);
    let phase = snapshot_fields.get("phase").map(|value| {
        value
            .strip_prefix('"')
            .and_then(|trimmed| trimmed.strip_suffix('"'))
            .unwrap_or(value)
            .to_owned()
    });
    let is_initial = attrs.contains("style = filled") || attrs.contains("style=filled");

    Ok(Some(TlcDotState {
        id,
        phase,
        snapshot_fields,
        is_initial,
    }))
}

fn parse_tlc_dot_edge_line(line: &str) -> Result<Option<(String, String, String)>> {
    let Some(arrow) = line.find("->") else {
        return Ok(None);
    };
    let Some(bracket_start) = line.find('[') else {
        return Ok(None);
    };
    if arrow > bracket_start {
        return Ok(None);
    }
    let Some(bracket_end) = line.rfind(']') else {
        return Ok(None);
    };

    let from = line[..arrow].trim().trim_end_matches(';').to_owned();
    let to = line[(arrow + 2)..bracket_start]
        .trim()
        .trim_end_matches(';')
        .to_owned();
    let attrs = &line[(bracket_start + 1)..bracket_end];
    let label = parse_tlc_dot_attribute(attrs, "label").unwrap_or_else(|| "<unlabeled>".into());
    Ok(Some((from, to, label)))
}

fn parse_tlc_dot_attribute(attrs: &str, name: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(relative) = attrs[search_from..].find(name) {
        let start = search_from + relative;
        let mut cursor = start + name.len();
        while matches!(attrs.as_bytes().get(cursor), Some(b' ' | b'\t')) {
            cursor += 1;
        }
        if attrs.as_bytes().get(cursor).copied() != Some(b'=') {
            search_from = start + name.len();
            continue;
        }
        cursor += 1;
        while matches!(attrs.as_bytes().get(cursor), Some(b' ' | b'\t')) {
            cursor += 1;
        }
        if attrs.as_bytes().get(cursor).copied() != Some(b'"') {
            return None;
        }
        return parse_tlc_dot_quoted_string(&attrs[cursor..]).map(|(value, _)| value);
    }
    None
}

fn parse_tlc_dot_quoted_string(input: &str) -> Option<(String, usize)> {
    if !input.starts_with('"') {
        return None;
    }

    let mut out = String::new();
    let mut escaped = false;
    for (offset, ch) in input[1..].char_indices() {
        if escaped {
            match ch {
                'n' | 'l' => out.push('\n'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
            escaped = false;
            continue;
        }

        match ch {
            '\\' => escaped = true,
            '"' => return Some((out, offset + 2)),
            other => out.push(other),
        }
    }

    None
}

fn parse_snapshot_fields(label: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    for line in label.lines() {
        let line = line.trim_start();
        let line = line
            .strip_prefix("/\\ ")
            .or_else(|| line.strip_prefix("/\\"))
            .unwrap_or(line);
        if let Some((field, value)) = line.split_once(" = ") {
            fields.insert(field.trim().to_owned(), value.trim().to_owned());
        }
    }
    fields
}

fn hopcroft_partition_refinement(
    graph: &TlcDotGraph,
    observation: HopcroftObservation,
) -> HopcroftQuotient {
    hopcroft_partition_refinement_with_spec(graph, &HopcroftObservationSpec::Builtin(observation))
}

fn hopcroft_partition_refinement_with_spec(
    graph: &TlcDotGraph,
    observation: &HopcroftObservationSpec,
) -> HopcroftQuotient {
    let mut partition = seed_hopcroft_partition_with_spec(graph, observation);

    loop {
        let signatures = graph
            .states
            .iter()
            .enumerate()
            .map(|(state_idx, state)| {
                let mut by_label = BTreeMap::<String, BTreeSet<usize>>::new();
                for &edge_idx in &graph.outgoing[state_idx] {
                    let edge = &graph.edges[edge_idx];
                    by_label
                        .entry(edge.label.clone())
                        .or_default()
                        .insert(partition[edge.to]);
                }

                HopcroftStateSignature {
                    observation: hopcroft_observation_key_with_spec(state, observation),
                    outgoing: by_label
                        .into_iter()
                        .map(|(label, targets)| (label, targets.into_iter().collect()))
                        .collect(),
                }
            })
            .collect::<Vec<_>>();

        let mut groups = BTreeMap::<HopcroftStateSignature, Vec<usize>>::new();
        for (state_idx, signature) in signatures.into_iter().enumerate() {
            groups.entry(signature).or_default().push(state_idx);
        }

        let mut blocks = groups.into_values().collect::<Vec<_>>();
        blocks.sort_by_key(|members| members.first().copied().unwrap_or(usize::MAX));

        let mut next_partition = vec![0; graph.states.len()];
        for (block_id, members) in blocks.iter().enumerate() {
            for &state_idx in members {
                next_partition[state_idx] = block_id;
            }
        }

        if next_partition == partition {
            return HopcroftQuotient {
                partition_by_state: next_partition,
                blocks,
            };
        }

        partition = next_partition;
    }
}

fn seed_hopcroft_partition_with_spec(
    graph: &TlcDotGraph,
    observation: &HopcroftObservationSpec,
) -> Vec<usize> {
    let mut groups = BTreeMap::<String, Vec<usize>>::new();
    for (state_idx, state) in graph.states.iter().enumerate() {
        groups
            .entry(hopcroft_observation_key_with_spec(state, observation))
            .or_default()
            .push(state_idx);
    }

    let mut blocks = groups.into_values().collect::<Vec<_>>();
    blocks.sort_by_key(|members| members.first().copied().unwrap_or(usize::MAX));

    let mut partition = vec![0; graph.states.len()];
    for (block_id, members) in blocks.iter().enumerate() {
        for &state_idx in members {
            partition[state_idx] = block_id;
        }
    }
    partition
}

fn hopcroft_observation_key_with_spec(
    state: &TlcDotState,
    observation: &HopcroftObservationSpec,
) -> String {
    match observation {
        HopcroftObservationSpec::Builtin(HopcroftObservation::None) => String::new(),
        HopcroftObservationSpec::Builtin(HopcroftObservation::Phase) => {
            state.phase.clone().unwrap_or_else(|| "<unknown>".into())
        }
        HopcroftObservationSpec::Builtin(HopcroftObservation::Full) => state
            .snapshot_fields
            .iter()
            .filter(|(field, _)| field.as_str() != "model_step_count")
            .map(|(field, value)| format!("{field} = {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
        HopcroftObservationSpec::Fields(fields) => state
            .snapshot_fields
            .iter()
            .filter(|(field, _)| fields.contains(*field) && is_extended_state_field(field))
            .map(|(field, value)| format!("{field} = {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
        HopcroftObservationSpec::AllExceptFields(excluded) => state
            .snapshot_fields
            .iter()
            .filter(|(field, _)| {
                is_extended_state_field(field) && !excluded.contains((*field).as_str())
            })
            .map(|(field, value)| format!("{field} = {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn is_extended_state_field(field: &str) -> bool {
    field != "phase" && field != "model_step_count"
}

fn summarize_hopcroft_target(
    target: HopcroftTarget<'_>,
    observation: HopcroftObservation,
    audit_map: bool,
    graph: &TlcDotGraph,
    quotient: &HopcroftQuotient,
    tlc_output: &str,
) -> HopcroftSummary {
    let mixed_phase_blocks = quotient
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(block_id, members)| {
            let summary = summarize_hopcroft_block(block_id, members, graph, quotient);
            (summary.phases.len() > 1).then_some(summary)
        })
        .collect::<Vec<_>>();

    let mut largest_blocks = quotient
        .blocks
        .iter()
        .enumerate()
        .map(|(block_id, members)| summarize_hopcroft_block(block_id, members, graph, quotient))
        .collect::<Vec<_>>();
    largest_blocks.sort_by(|left, right| {
        right
            .size
            .cmp(&left.size)
            .then_with(|| left.block.cmp(&right.block))
    });
    largest_blocks.truncate(10);

    let initial_blocks = graph
        .initial_states
        .iter()
        .map(|state_idx| quotient.partition_by_state[*state_idx])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    let reduction_states = graph.states.len().saturating_sub(quotient.blocks.len());
    let reduction_percent = if graph.states.is_empty() {
        0.0
    } else {
        ((reduction_states as f64) / (graph.states.len() as f64)) * 100.0
    };
    let mixed_phase_pairs =
        summarize_hopcroft_phase_pairs(graph, quotient, target.machine_schema, audit_map);
    let field_audit = if audit_map {
        summarize_hopcroft_field_audit(graph)
    } else {
        None
    };
    let largest_mixed_phase_block_field_projection =
        summarize_largest_mixed_phase_block_field_projection(graph, quotient, &mixed_phase_blocks);

    HopcroftSummary {
        kind: target.kind.into(),
        name: target.display_name.into(),
        slug: target.slug.into(),
        observation,
        reachable_states: graph.states.len(),
        edge_count: graph.edges.len(),
        quotient_states: quotient.blocks.len(),
        reduction_states,
        reduction_percent,
        initial_blocks,
        mixed_phase_blocks,
        mixed_phase_pairs,
        field_audit,
        largest_mixed_phase_block_field_projection,
        largest_blocks,
        tlc: parse_tlc_graph_stats(tlc_output),
    }
}

fn summarize_hopcroft_phase_pairs(
    graph: &TlcDotGraph,
    quotient: &HopcroftQuotient,
    machine_schema: Option<&MachineSchema>,
    audit_map: bool,
) -> Vec<HopcroftPhasePairSummary> {
    let mut pairs = BTreeMap::<(String, String), HopcroftPhasePairAccumulator>::new();

    for (block_id, members) in quotient.blocks.iter().enumerate() {
        let mut representatives = BTreeMap::<String, usize>::new();
        for &state_idx in members {
            if let Some(phase) = graph.states[state_idx].phase.clone() {
                representatives.entry(phase).or_insert(state_idx);
            }
        }

        let phases = representatives.keys().cloned().collect::<Vec<_>>();
        for (idx, left) in phases.iter().enumerate() {
            for right in phases.iter().skip(idx + 1) {
                let Some(&left_state_idx) = representatives.get(left) else {
                    continue;
                };
                let Some(&right_state_idx) = representatives.get(right) else {
                    continue;
                };
                let key = (left.clone(), right.clone());
                let entry = pairs.entry(key).or_default();
                entry.blocks.insert(block_id);
                entry.total_block_members += members.len();
                if audit_map {
                    entry.witness_pairs.push(HopcroftWitnessPair {
                        block: block_id,
                        left_state_idx,
                        right_state_idx,
                    });
                }
            }
        }
    }

    let transition_input_variants = machine_schema.map(transition_input_variant_map);
    let mut summaries = pairs
        .into_iter()
        .map(|((left_phase, right_phase), pair)| {
            let witness_pairs = pair.witness_pairs;
            let (field_difference_counts, sample_block_witnesses) = if audit_map {
                (
                    summarize_phase_pair_field_differences(graph, &witness_pairs),
                    summarize_phase_pair_sample_witnesses(
                        graph,
                        &witness_pairs,
                        transition_input_variants.as_ref(),
                    ),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            let schema_input_rows = if audit_map {
                machine_schema
                    .map(|schema| schema_input_rows_for_pair(schema, &left_phase, &right_phase))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let schema_input_counts = summarize_schema_input_counts(&schema_input_rows);

            HopcroftPhasePairSummary {
                left_phase,
                right_phase,
                blocks: pair.blocks.into_iter().collect(),
                total_block_members: pair.total_block_members,
                field_difference_counts,
                schema_input_counts,
                schema_input_rows,
                sample_block_witnesses,
            }
        })
        .collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        right
            .total_block_members
            .cmp(&left.total_block_members)
            .then_with(|| left.left_phase.cmp(&right.left_phase))
            .then_with(|| left.right_phase.cmp(&right.right_phase))
    });
    summaries
}

fn summarize_hopcroft_field_audit(graph: &TlcDotGraph) -> Option<HopcroftFieldAuditSummary> {
    let fields = graph_field_names(graph);
    if fields.is_empty() {
        return None;
    }

    let mut summaries = Vec::new();
    for field in fields {
        let only_spec = HopcroftObservationSpec::Fields(BTreeSet::from([field.clone()]));
        let only_quotient = hopcroft_partition_refinement_with_spec(graph, &only_spec);
        let only_reduction_states = graph
            .states
            .len()
            .saturating_sub(only_quotient.blocks.len());
        let only_reduction_percent = reduction_percent(only_reduction_states, graph.states.len());

        let all_except_spec =
            HopcroftObservationSpec::AllExceptFields(BTreeSet::from([field.clone()]));
        let all_except_quotient = hopcroft_partition_refinement_with_spec(graph, &all_except_spec);
        let all_except_reduction_states = graph
            .states
            .len()
            .saturating_sub(all_except_quotient.blocks.len());
        let all_except_reduction_percent =
            reduction_percent(all_except_reduction_states, graph.states.len());

        summaries.push(HopcroftFieldImpactSummary {
            all_except_collapsed_states: all_except_reduction_states,
            field,
            only_quotient_states: only_quotient.blocks.len(),
            only_reduction_states,
            only_reduction_percent,
            all_except_quotient_states: all_except_quotient.blocks.len(),
            all_except_reduction_states,
            all_except_reduction_percent,
        });
    }

    summaries.sort_by(|left, right| {
        right
            .all_except_collapsed_states
            .cmp(&left.all_except_collapsed_states)
            .then_with(|| right.only_quotient_states.cmp(&left.only_quotient_states))
            .then_with(|| left.field.cmp(&right.field))
    });

    Some(HopcroftFieldAuditSummary {
        field_count: summaries.len(),
        fields: summaries,
    })
}

fn summarize_largest_mixed_phase_block_field_projection(
    graph: &TlcDotGraph,
    quotient: &HopcroftQuotient,
    mixed_phase_blocks: &[HopcroftBlockSummary],
) -> Option<HopcroftBlockFieldProjectionSummary> {
    let largest = mixed_phase_blocks.iter().max_by(|left, right| {
        left.size
            .cmp(&right.size)
            .then_with(|| right.block.cmp(&left.block))
    })?;
    let members = quotient.blocks.get(largest.block)?;
    let fields = members
        .iter()
        .flat_map(|state_idx| graph.states[*state_idx].snapshot_fields.keys().cloned())
        .filter(|field| is_extended_state_field(field))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();

    let tuple_phase_map = members
        .iter()
        .map(|state_idx| {
            let state = &graph.states[*state_idx];
            let tuple = fields
                .iter()
                .map(|field| snapshot_field_value(state, field))
                .collect::<Vec<_>>();
            let phase = state.phase.clone().unwrap_or_else(|| "<missing>".into());
            (tuple, phase)
        })
        .fold(
            BTreeMap::<Vec<String>, BTreeSet<String>>::new(),
            |mut acc, (tuple, phase)| {
                acc.entry(tuple).or_default().insert(phase);
                acc
            },
        );
    let distinct_tuples = tuple_phase_map.len();
    let phase_overlay_tuple_count = tuple_phase_map
        .values()
        .filter(|phases| phases.len() > 1)
        .count();
    let max_phases_per_tuple = tuple_phase_map
        .values()
        .map(BTreeSet::len)
        .max()
        .unwrap_or_default();

    let mut summaries = Vec::new();
    for field in &fields {
        let mut buckets = BTreeMap::<String, (usize, BTreeMap<String, usize>)>::new();
        for &state_idx in members {
            let state = &graph.states[state_idx];
            let value = snapshot_field_value(state, field);
            let entry = buckets.entry(value).or_default();
            entry.0 += 1;
            if let Some(phase) = &state.phase {
                *entry.1.entry(phase.clone()).or_default() += 1;
            }
        }

        let distinct_values = buckets.len();
        let largest_bucket_size = buckets
            .values()
            .map(|(count, _)| *count)
            .max()
            .unwrap_or_default();
        let mut top_values = buckets
            .into_iter()
            .map(|(value, (count, phases))| HopcroftBlockFieldValueSummary {
                value,
                count,
                phases,
            })
            .collect::<Vec<_>>();
        top_values.sort_by(|left, right| {
            right
                .count
                .cmp(&left.count)
                .then_with(|| left.value.cmp(&right.value))
        });
        let omitted_value_count = distinct_values.saturating_sub(top_values.len().min(8));
        top_values.truncate(8);

        summaries.push(HopcroftBlockFieldProjectionFieldSummary {
            field: field.clone(),
            distinct_values,
            largest_bucket_size,
            largest_bucket_percent: reduction_percent(largest_bucket_size, members.len()),
            omitted_value_count,
            top_values,
        });
    }

    summaries.sort_by(|left, right| {
        right
            .distinct_values
            .cmp(&left.distinct_values)
            .then_with(|| {
                left.largest_bucket_percent
                    .partial_cmp(&right.largest_bucket_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.field.cmp(&right.field))
    });

    Some(HopcroftBlockFieldProjectionSummary {
        block: largest.block,
        size: largest.size,
        phases: largest.phases.clone(),
        field_count: fields.len(),
        distinct_tuples,
        phase_overlay_tuple_count,
        max_phases_per_tuple,
        fields: summaries,
    })
}

fn graph_field_names(graph: &TlcDotGraph) -> Vec<String> {
    graph
        .states
        .iter()
        .flat_map(|state| state.snapshot_fields.keys().cloned())
        .filter(|field| is_extended_state_field(field))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn snapshot_field_value(state: &TlcDotState, field: &str) -> String {
    state
        .snapshot_fields
        .get(field)
        .cloned()
        .unwrap_or_else(|| "<missing>".into())
}

fn reduction_percent(reduction_states: usize, reachable_states: usize) -> f64 {
    if reachable_states == 0 {
        0.0
    } else {
        ((reduction_states as f64) / (reachable_states as f64)) * 100.0
    }
}

fn summarize_phase_pair_field_differences(
    graph: &TlcDotGraph,
    witness_pairs: &[HopcroftWitnessPair],
) -> Vec<HopcroftFieldDifferenceCount> {
    let mut counts = BTreeMap::<String, (usize, usize)>::new();

    for witness in witness_pairs {
        let left = &graph.states[witness.left_state_idx];
        let right = &graph.states[witness.right_state_idx];
        let fields = left
            .snapshot_fields
            .keys()
            .chain(right.snapshot_fields.keys())
            .filter(|field| is_extended_state_field(field))
            .cloned()
            .collect::<BTreeSet<_>>();

        for field in fields {
            let left_value = left
                .snapshot_fields
                .get(&field)
                .map(String::as_str)
                .unwrap_or("<missing>");
            let right_value = right
                .snapshot_fields
                .get(&field)
                .map(String::as_str)
                .unwrap_or("<missing>");
            let entry = counts.entry(field).or_insert((0, 0));
            if left_value == right_value {
                entry.1 += 1;
            } else {
                entry.0 += 1;
            }
        }
    }

    let mut summaries = counts
        .into_iter()
        .map(
            |(field, (differing_blocks, equal_blocks))| HopcroftFieldDifferenceCount {
                field,
                differing_blocks,
                equal_blocks,
            },
        )
        .collect::<Vec<_>>();
    summaries.sort_by(|left, right| {
        right
            .differing_blocks
            .cmp(&left.differing_blocks)
            .then_with(|| right.equal_blocks.cmp(&left.equal_blocks))
            .then_with(|| left.field.cmp(&right.field))
    });
    summaries
}

fn summarize_phase_pair_sample_witnesses(
    graph: &TlcDotGraph,
    witness_pairs: &[HopcroftWitnessPair],
    transition_input_variants: Option<&BTreeMap<String, String>>,
) -> Vec<HopcroftStatePairWitness> {
    witness_pairs
        .iter()
        .take(4)
        .map(|witness| {
            let left = &graph.states[witness.left_state_idx];
            let right = &graph.states[witness.right_state_idx];
            let differing_fields = left
                .snapshot_fields
                .keys()
                .chain(right.snapshot_fields.keys())
                .filter(|field| is_extended_state_field(field))
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter_map(|field| {
                    let left_value = left
                        .snapshot_fields
                        .get(&field)
                        .cloned()
                        .unwrap_or_else(|| "<missing>".into());
                    let right_value = right
                        .snapshot_fields
                        .get(&field)
                        .cloned()
                        .unwrap_or_else(|| "<missing>".into());
                    (left_value != right_value).then_some((
                        field,
                        HopcroftFieldPairValues {
                            left_value,
                            right_value,
                        },
                    ))
                })
                .collect::<BTreeMap<_, _>>();

            HopcroftStatePairWitness {
                block: witness.block,
                left_state_id: left.id.clone(),
                right_state_id: right.id.clone(),
                shared_input_witnesses: transition_input_variants
                    .map(|index| {
                        shared_input_witnesses_for_state(graph, witness.left_state_idx, index)
                    })
                    .unwrap_or_default(),
                differing_fields,
            }
        })
        .collect()
}

fn shared_input_witnesses_for_state(
    graph: &TlcDotGraph,
    state_idx: usize,
    transition_input_variants: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<String>> {
    let mut inputs = BTreeMap::<String, BTreeSet<String>>::new();
    for &edge_idx in &graph.outgoing[state_idx] {
        let edge = &graph.edges[edge_idx];
        let Some(input_variant) = transition_input_variants.get(&edge.label) else {
            continue;
        };
        inputs
            .entry(input_variant.clone())
            .or_default()
            .insert(edge.label.clone());
    }

    inputs
        .into_iter()
        .map(|(input_variant, transitions)| (input_variant, transitions.into_iter().collect()))
        .collect()
}

fn transition_input_variant_map(schema: &MachineSchema) -> BTreeMap<String, String> {
    schema
        .transitions
        .iter()
        .filter(|transition| transition.on.kind() == TriggerKind::Input)
        .map(|transition| {
            (
                transition.name.as_str().to_owned(),
                transition.on.variant_str().to_owned(),
            )
        })
        .collect()
}

fn schema_input_rows_for_pair(
    schema: &MachineSchema,
    left_phase: &str,
    right_phase: &str,
) -> Vec<HopcroftSchemaInputRow> {
    let mut rows = Vec::new();

    for input_variant in &schema.inputs.variants {
        let left = schema_transition_summaries_for_phase_input(
            schema,
            left_phase,
            input_variant.name.as_str(),
        );
        let right = schema_transition_summaries_for_phase_input(
            schema,
            right_phase,
            input_variant.name.as_str(),
        );
        if left.is_empty() && right.is_empty() {
            continue;
        }

        rows.push(HopcroftSchemaInputRow {
            input_variant: input_variant.name.as_str().to_owned(),
            classification: classify_schema_input_row(&left, &right),
            left,
            right,
        });
    }

    rows
}

fn schema_transition_summaries_for_phase_input(
    schema: &MachineSchema,
    phase: &str,
    input_variant: &str,
) -> Vec<HopcroftSchemaTransitionSummary> {
    let mut summaries = schema
        .transitions
        .iter()
        .filter(|transition| {
            transition.on.kind() == TriggerKind::Input
                && transition.on.variant_str() == input_variant
                && transition.from.iter().any(|from| from.as_str() == phase)
        })
        .map(|transition| HopcroftSchemaTransitionSummary {
            transition: transition.name.as_str().to_owned(),
            to_phase: transition.to.as_str().to_owned(),
            binding_names: transition
                .on
                .bindings()
                .iter()
                .map(|b| b.as_str().to_owned())
                .collect(),
            guard_names: transition
                .guards
                .iter()
                .map(|guard| guard.name.as_str().to_owned())
                .collect(),
            update_count: transition.updates.len(),
            effect_variants: transition
                .emit
                .iter()
                .map(|effect| effect.variant.as_str().to_owned())
                .collect(),
        })
        .collect::<Vec<_>>();

    summaries.sort_by(|left, right| left.transition.cmp(&right.transition));
    summaries
}

fn classify_schema_input_row(
    left: &[HopcroftSchemaTransitionSummary],
    right: &[HopcroftSchemaTransitionSummary],
) -> HopcroftSchemaInputClassification {
    if left.is_empty() && !right.is_empty() {
        return HopcroftSchemaInputClassification::RightOnly;
    }
    if !left.is_empty() && right.is_empty() {
        return HopcroftSchemaInputClassification::LeftOnly;
    }

    let left_surface = left
        .iter()
        .map(|summary| {
            (
                summary.to_phase.clone(),
                summary.binding_names.clone(),
                summary.guard_names.clone(),
                summary.update_count,
                summary.effect_variants.clone(),
            )
        })
        .collect::<BTreeSet<_>>();
    let right_surface = right
        .iter()
        .map(|summary| {
            (
                summary.to_phase.clone(),
                summary.binding_names.clone(),
                summary.guard_names.clone(),
                summary.update_count,
                summary.effect_variants.clone(),
            )
        })
        .collect::<BTreeSet<_>>();

    if left_surface == right_surface {
        HopcroftSchemaInputClassification::SameSurface
    } else {
        HopcroftSchemaInputClassification::DifferentSurface
    }
}

fn summarize_schema_input_counts(rows: &[HopcroftSchemaInputRow]) -> HopcroftSchemaInputCounts {
    let mut counts = HopcroftSchemaInputCounts::default();
    for row in rows {
        match row.classification {
            HopcroftSchemaInputClassification::SameSurface => counts.same_surface += 1,
            HopcroftSchemaInputClassification::DifferentSurface => counts.different_surface += 1,
            HopcroftSchemaInputClassification::LeftOnly => counts.left_only += 1,
            HopcroftSchemaInputClassification::RightOnly => counts.right_only += 1,
        }
    }
    counts
}

fn summarize_hopcroft_block(
    block_id: usize,
    members: &[usize],
    graph: &TlcDotGraph,
    quotient: &HopcroftQuotient,
) -> HopcroftBlockSummary {
    let phases = members
        .iter()
        .filter_map(|state_idx| graph.states[*state_idx].phase.clone())
        .fold(BTreeMap::<String, usize>::new(), |mut acc, phase| {
            *acc.entry(phase).or_default() += 1;
            acc
        });

    let representative = members.first().copied().unwrap_or(0);
    let outgoing = graph.outgoing[representative]
        .iter()
        .fold(
            BTreeMap::<String, BTreeSet<usize>>::new(),
            |mut acc, edge_idx| {
                let edge = &graph.edges[*edge_idx];
                acc.entry(edge.label.clone())
                    .or_default()
                    .insert(quotient.partition_by_state[edge.to]);
                acc
            },
        )
        .into_iter()
        .map(|(label, targets)| (label, targets.into_iter().collect()))
        .collect::<BTreeMap<_, _>>();

    HopcroftBlockSummary {
        block: block_id,
        size: members.len(),
        phases,
        representative_state_id: graph.states[representative].id.clone(),
        representative_phase: graph.states[representative].phase.clone(),
        outgoing,
    }
}

fn parse_tlc_graph_stats(output: &str) -> TlcGraphStats {
    let mut stats = TlcGraphStats::default();

    for line in output.lines() {
        let line = line.trim();
        if line.contains("states generated") && line.contains("distinct states found") {
            let fragments = line.split(',').collect::<Vec<_>>();
            if let Some(generated) = fragments
                .first()
                .and_then(|fragment| fragment.split_whitespace().next())
                .and_then(|value| value.parse::<u64>().ok())
            {
                stats.generated_states = Some(generated);
            }
            if let Some(distinct) = fragments
                .get(1)
                .and_then(|fragment| fragment.split_whitespace().next())
                .and_then(|value| value.parse::<u64>().ok())
            {
                stats.distinct_states = Some(distinct);
            }
        }

        if let Some(prefix) = line.strip_prefix("The depth of the complete state graph search is ")
        {
            let depth = prefix.trim_end_matches('.').trim();
            if let Ok(parsed) = depth.parse::<u64>() {
                stats.depth = Some(parsed);
            }
        }
    }

    stats
}

fn print_hopcroft_summary(summary: &HopcroftSummary) {
    println!("{}: {}", summary.kind, summary.name);
    println!(
        "  reachable={} edges={} quotient={} reduced={} ({:.1}%)",
        summary.reachable_states,
        summary.edge_count,
        summary.quotient_states,
        summary.reduction_states,
        summary.reduction_percent
    );
    if let Some(generated) = summary.tlc.generated_states {
        println!(
            "  tlc generated={} distinct={:?} depth={:?}",
            generated, summary.tlc.distinct_states, summary.tlc.depth
        );
    }
    if summary.mixed_phase_blocks.is_empty() {
        println!("  phase-mixed blocks: none");
    } else {
        println!("  phase-mixed blocks:");
        for block in summary.mixed_phase_blocks.iter().take(8) {
            println!(
                "    - block {} size {} phases {:?}",
                block.block, block.size, block.phases
            );
        }
        println!("  mixed-phase pairs:");
        for pair in summary.mixed_phase_pairs.iter().take(8) {
            println!(
                "    - {} <-> {} across blocks {:?} ({} states, schema same={} diff={} left={} right={})",
                pair.left_phase,
                pair.right_phase,
                pair.blocks,
                pair.total_block_members,
                pair.schema_input_counts.same_surface,
                pair.schema_input_counts.different_surface,
                pair.schema_input_counts.left_only,
                pair.schema_input_counts.right_only
            );
        }
    }
    if let Some(field_audit) = &summary.field_audit {
        println!("  field audit:");
        for field in field_audit.fields.iter().take(8) {
            println!(
                "    - {}: only={} | all_except={} (collapse_without={} / {:.1}%)",
                field.field,
                field.only_quotient_states,
                field.all_except_quotient_states,
                field.all_except_collapsed_states,
                field.all_except_reduction_percent
            );
        }
    }
    if let Some(block_projection) = &summary.largest_mixed_phase_block_field_projection {
        println!(
            "  largest mixed-block field projection: block {} size {} tuples={} phase_overlay={} max_phases_per_tuple={} fields={}",
            block_projection.block,
            block_projection.size,
            block_projection.distinct_tuples,
            block_projection.phase_overlay_tuple_count,
            block_projection.max_phases_per_tuple,
            block_projection.field_count
        );
        for field in block_projection.fields.iter().take(8) {
            let top_values = field
                .top_values
                .iter()
                .take(3)
                .map(|value| {
                    format!(
                        "{} ({})",
                        summarize_snapshot_value_for_cli(&value.value),
                        value.count
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            println!(
                "    - {}: distinct={} largest_bucket={} ({:.1}%) top=[{}{}]",
                field.field,
                field.distinct_values,
                field.largest_bucket_size,
                field.largest_bucket_percent,
                top_values,
                if field.omitted_value_count == 0 {
                    String::new()
                } else {
                    format!(", +{} more", field.omitted_value_count)
                }
            );
        }
    }
    println!("  largest blocks:");
    for block in summary.largest_blocks.iter().take(5) {
        println!(
            "    - block {} size {} phase {:?}",
            block.block, block.size, block.representative_phase
        );
    }
}

fn summarize_snapshot_value_for_cli(value: &str) -> String {
    let compact = value.replace('\n', " ");
    const LIMIT: usize = 40;
    if compact.chars().count() > LIMIT {
        let truncated = compact.chars().take(LIMIT - 1).collect::<String>();
        format!("{truncated}…")
    } else {
        compact
    }
}

fn generated_kernel_module_slug(machine_name: impl AsRef<str>) -> String {
    let machine_name = machine_name.as_ref();
    match machine_name {
        "MeerkatMachine" => "meerkat".into(),
        "MobMachine" => "mob".into(),
        _ => to_snake_case(machine_name.strip_suffix("Machine").unwrap_or(machine_name)),
    }
}

pub fn machine_slug(machine_name: impl AsRef<str>) -> String {
    let machine_name = machine_name.as_ref();
    match machine_name {
        "MeerkatMachine" => return "meerkat_machine".into(),
        "MobMachine" => return "mob_machine".into(),
        _ => {}
    }
    let trimmed = machine_name.strip_suffix("Machine").unwrap_or(machine_name);
    to_snake_case(trimmed)
}

fn legacy_machine_slug(machine_name: impl AsRef<str>) -> Option<&'static str> {
    match machine_name.as_ref() {
        "MeerkatMachine" => Some("meerkat"),
        "MobMachine" => Some("mob"),
        _ => None,
    }
}

pub fn composition_slug(name: impl AsRef<str>) -> String {
    to_snake_case(name.as_ref())
}

pub fn to_snake_case(value: &str) -> String {
    let mut out = String::new();
    let mut previous_is_sep = true;

    for ch in value.chars() {
        if ch == '_' || ch == '-' || ch == ' ' {
            if !previous_is_sep {
                out.push('_');
                previous_is_sep = true;
            }
            continue;
        }

        if ch.is_ascii_uppercase() {
            if !out.is_empty() && !previous_is_sep {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            previous_is_sep = false;
        } else {
            out.push(ch.to_ascii_lowercase());
            previous_is_sep = false;
        }
    }

    out.trim_matches('_').to_owned()
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;

#[cfg(test)]
#[allow(clippy::expect_used)]
mod guard_prefix_preparation_tests {
    use super::*;

    #[test]
    fn guard_prefix_preparation_binds_all_inputs_and_preserves_changed_companion() {
        let schema = meerkat_machine_schema::catalog::dsl::dsl_meerkat_machine();
        let canonical = render_machine_verification_artifacts(&schema).expect("canonical inputs");
        let original = tempfile::tempdir().expect("original directory");
        for (name, value) in [
            ("model.tla", canonical.model.as_str()),
            ("exclusivity.tla", canonical.exclusivity_model.as_str()),
            (
                "exclusivity-deep.cfg",
                canonical.exclusivity_deep_cfg.as_str(),
            ),
        ] {
            fs::write(original.path().join(name), value).expect("original file");
        }
        fs::write(
            original.path().join(guard_prefix_artifacts::MANIFEST_NAME),
            guard_prefix_artifacts::render_manifest(&schema).expect("manifest"),
        )
        .expect("write manifest");
        let prepared = prepare_guard_prefix_inputs(original.path(), &schema, VerifyProfile::Deep)
            .expect("prepare")
            .expect("admitted");
        prepared.verify_before_dispatch().expect("verified bytes");
        let receipt: serde_json::Value = serde_json::from_slice(
            &fs::read(prepared.path().join("guard-prefix-admission.json")).expect("receipt"),
        )
        .expect("JSON");
        assert_eq!(receipt["admission"], "optimized");
        assert_eq!(
            fs::read_to_string(prepared.path().join("model.tla")).expect("model"),
            canonical.model
        );
        assert_eq!(
            fs::read_to_string(prepared.path().join("exclusivity-deep.cfg")).expect("config"),
            canonical.exclusivity_deep_cfg
        );
        assert_eq!(
            fs::read_to_string(prepared.path().join("original-exclusivity.tla")).expect("incoming"),
            canonical.exclusivity_model
        );
        assert_ne!(
            fs::read_to_string(prepared.path().join("exclusivity.tla")).expect("output"),
            canonical.exclusivity_model
        );
        assert_eq!(
            fs::read_to_string(original.path().join("exclusivity.tla"))
                .expect("original untouched"),
            canonical.exclusivity_model
        );
        let mutated = canonical
            .exclusivity_model
            .replace("EXTENDS model", "EXTENDS model, LocalControl");
        fs::write(original.path().join("exclusivity.tla"), &mutated).expect("mutation");
        fs::write(
            original.path().join("LocalControl.tla"),
            "---- MODULE LocalControl ----\nLocalControlValue == TRUE\n====\n",
        )
        .expect("custom local import");
        let fallback = prepare_guard_prefix_inputs(original.path(), &schema, VerifyProfile::Deep)
            .expect("fallback preparation");
        assert!(
            fallback.is_none(),
            "refusal must keep the original directory and local imports"
        );
        assert_eq!(
            fs::read_to_string(original.path().join("exclusivity.tla")).expect("custom companion"),
            mutated
        );
        assert!(original.path().join("LocalControl.tla").is_file());
    }
}
