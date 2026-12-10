use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, ValueEnum};
use meerkat_machine_schema::{
    CompositionSchema, MachineSchema, canonical_composition_schemas, canonical_machine_schemas,
};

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
    /// TLC config profile to run.
    #[arg(long, value_enum, default_value_t = VerifyProfile::Ci)]
    profile: VerifyProfile,
    /// TLC worker count. Defaults to local core count or TLC_WORKERS.
    #[arg(long)]
    workers: Option<usize>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum VerifyProfile {
    Ci,
    Deep,
}

pub fn machine_codegen(_args: SelectionArgs) -> Result<()> {
    bail!("machine-codegen is not available through the xtask lib test harness")
}

pub fn machine_verify(_args: VerifyArgs) -> Result<()> {
    bail!("machine-verify is not available through the xtask lib test harness")
}

pub fn machine_check_drift(_args: SelectionArgs) -> Result<()> {
    bail!("machine-check-drift is not available through the xtask lib test harness")
}

pub struct Selection {
    pub machines: Vec<MachineEntry>,
    pub compositions: Vec<CompositionEntry>,
}

#[derive(Clone)]
pub struct MachineEntry {
    slug: String,
    pub schema: MachineSchema,
}

#[derive(Clone)]
pub struct CompositionEntry {
    slug: String,
    pub schema: CompositionSchema,
}

pub struct CanonicalRegistry {
    machines: Vec<MachineSchema>,
    compositions: Vec<CompositionSchema>,
}

impl CanonicalRegistry {
    pub fn load() -> Self {
        Self {
            machines: canonical_machine_schemas(),
            compositions: canonical_composition_schemas(),
        }
    }

    pub fn select(&self, args: &SelectionArgs) -> Result<Selection> {
        if !args.all && args.machines.is_empty() && args.compositions.is_empty() {
            bail!("select --all or provide at least one --machine/--composition");
        }

        let machine_entries = self
            .machines
            .iter()
            .map(|schema| MachineEntry {
                slug: machine_slug(schema.machine.as_str()),
                schema: schema.clone(),
            })
            .collect::<Vec<_>>();

        let composition_entries = self
            .compositions
            .iter()
            .map(|schema| CompositionEntry {
                slug: composition_slug(schema.name.as_str()),
                schema: schema.clone(),
            })
            .collect::<Vec<_>>();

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
                        || legacy_machine_slug(entry.schema.machine.as_str())
                            == Some(wanted.as_str())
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

pub fn repo_root() -> Result<PathBuf> {
    if let Some(root) = bazel_runfiles_workspace_root() {
        return Ok(root);
    }
    if let Some(root) = env::var_os("MEERKAT_MACHINE_ROOT") {
        return Ok(PathBuf::from(root));
    }

    workspace_root()
}

fn bazel_runfiles_workspace_root() -> Option<PathBuf> {
    let workspace = env::var("TEST_WORKSPACE").ok()?;
    for base in [env::var_os("TEST_SRCDIR"), env::var_os("RUNFILES_DIR")] {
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

pub fn machine_model_path(root: &Path, slug: &str) -> PathBuf {
    machine_dir(root, slug).join("model.tla")
}

pub fn composition_model_path(root: &Path, slug: &str) -> PathBuf {
    composition_dir(root, slug).join("model.tla")
}

pub fn machine_codegen_at_root(root: &Path, selection: &Selection) -> Result<()> {
    run_xtask(root, "machine-codegen", selection).map(|_| ())
}

pub fn collect_drift_mismatches(root: &Path, selection: &Selection) -> Result<Vec<String>> {
    let output = run_xtask(root, "machine-check-drift", selection)?;
    if output.status.success() {
        return Ok(Vec::new());
    }

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mismatches = combined
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("- "))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();

    if mismatches.is_empty() {
        // Name the exit status: a child killed by a signal (an OOM kill is
        // silent) leaves no message, and the remote unit lane reported exactly
        // that on 2026-09-23 with nothing to distinguish it from a real error.
        bail!(
            "machine-check-drift failed ({}) without parsable mismatches:\n{combined}",
            output.status
        );
    }

    Ok(mismatches)
}

fn run_xtask(root: &Path, subcommand: &str, selection: &Selection) -> Result<std::process::Output> {
    let workspace = workspace_root()?;
    let repo_cargo = workspace.join("scripts/repo-cargo");
    let cargo = if repo_cargo.exists() {
        repo_cargo
    } else {
        std::env::var_os("CARGO")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("cargo"))
    };
    let mut cmd = Command::new(cargo);
    cmd.arg("run")
        .arg("-p")
        .arg("xtask")
        .arg("--features")
        .arg("machine-authority")
        .arg("--")
        .arg(subcommand)
        .env("MEERKAT_MACHINE_ROOT", root)
        .current_dir(&workspace);

    for machine in &selection.machines {
        cmd.arg("--machine").arg(&machine.slug);
    }
    for composition in &selection.compositions {
        cmd.arg("--composition").arg(&composition.slug);
    }

    let output = cmd.output().with_context(|| {
        format!(
            "run repo-cargo xtask {subcommand} for repo root override {}",
            root.display()
        )
    })?;

    if output.status.success() || subcommand == "machine-check-drift" {
        return Ok(output);
    }

    bail!(
        "cargo xtask {subcommand} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    )
}

fn workspace_root() -> Result<PathBuf> {
    if let Some(root) = env::var_os("MEERKAT_WORKSPACE_ROOT") {
        return Ok(PathBuf::from(root));
    }
    if let Ok(root) = env::current_dir()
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

fn machine_dir(root: &Path, slug: &str) -> PathBuf {
    root.join("specs").join("machines").join(slug)
}

fn composition_dir(root: &Path, slug: &str) -> PathBuf {
    root.join("specs").join("compositions").join(slug)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
struct OwnerTestSpec {
    package: &'static str,
    target: &'static str,
    filter: &'static str,
    /// The package's test features (scripts/ci-products.mjs testFeaturesOf):
    /// no dev-dependency turns them on, and its lib test stops on the
    /// test-feature canary without them.
    features: &'static [&'static str],
}

#[allow(dead_code)]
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

pub fn machine_slug(machine_name: &str) -> String {
    match machine_name {
        "MeerkatMachine" => return "meerkat_machine".into(),
        "MobMachine" => return "mob_machine".into(),
        _ => {}
    }
    let trimmed = machine_name.strip_suffix("Machine").unwrap_or(machine_name);
    to_snake_case(trimmed)
}

fn legacy_machine_slug(machine_name: &str) -> Option<&'static str> {
    match machine_name {
        "MeerkatMachine" => Some("meerkat"),
        "MobMachine" => Some("mob"),
        _ => None,
    }
}

pub fn composition_slug(name: &str) -> String {
    to_snake_case(name)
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
