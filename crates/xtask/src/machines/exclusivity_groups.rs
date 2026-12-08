//! The scheduled matrix is also the companion partition. Every group checks
//! the entire partition against the canonical registry before running TLC.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;

use super::{CanonicalRegistry, machine_slug};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    group: String,
    timeout_minutes: u64,
    machines: Vec<String>,
}

fn read_workflow(root: &Path) -> Result<Value> {
    let path = root.join(".github/workflows/nightly.yml");
    let source = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let mut options = serde_saphyr::Options::default();
    options.strict_booleans = true;
    options.merge_keys = serde_saphyr::MergeKeyPolicy::AsOrdinary;
    options.duplicate_keys = serde_saphyr::DuplicateKeyPolicy::Error;
    options.reject_unsupported_tags = true;
    serde_saphyr::from_str_with_options(&source, options)
        .with_context(|| format!("parse {}", path.display()))
}

fn validate_groups(workflow: &Value, canonical: &BTreeSet<String>) -> Result<Vec<Group>> {
    let job = &workflow["jobs"]["machine-verify-exclusivity"];
    ensure!(
        job["strategy"]["fail-fast"] == false,
        "exclusivity groups must not cancel siblings"
    );
    ensure!(
        job["strategy"]["max-parallel"] == 2,
        "exclusivity groups use at most two runners"
    );
    ensure!(
        job["timeout-minutes"] == "${{ matrix.timeout_minutes }}",
        "each exclusivity group needs its own timeout"
    );
    ensure!(
        job["env"]["MACHINE_EXCLUSIVITY_GROUP"] == "${{ matrix.group }}",
        "each matrix row must select its own exclusivity group"
    );
    let matrix = job["strategy"]["matrix"]
        .as_object()
        .context("exclusivity matrix must be a static include list")?;
    ensure!(
        matrix.len() == 1 && matrix.contains_key("include"),
        "exclusivity matrix must contain only include, with no expanding axes or exclusions"
    );
    let groups: Vec<Group> = serde_json::from_value(matrix["include"].clone())
        .context("parse exclusivity matrix rows")?;
    ensure!(!groups.is_empty(), "exclusivity matrix has no groups");
    let mut ids = BTreeSet::new();
    let mut assigned = BTreeSet::new();
    for group in &groups {
        ensure!(
            !group.group.is_empty()
                && group
                    .group
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_'),
            "invalid exclusivity group name {:?}",
            group.group
        );
        ensure!(
            ids.insert(group.group.as_str()),
            "duplicate exclusivity group {}",
            group.group
        );
        ensure!(
            (1..=360).contains(&group.timeout_minutes),
            "invalid timeout for exclusivity group {}",
            group.group
        );
        ensure!(
            !group.machines.is_empty(),
            "empty exclusivity group {}",
            group.group
        );
        for machine in &group.machines {
            ensure!(
                canonical.contains(machine),
                "unknown exclusivity companion {machine}"
            );
            ensure!(
                assigned.insert(machine.clone()),
                "duplicate exclusivity companion {machine}"
            );
        }
    }
    let missing: Vec<_> = canonical.difference(&assigned).collect();
    ensure!(
        missing.is_empty(),
        "missing exclusivity companions: {missing:?}"
    );
    ensure!(
        ids.contains("session_document"),
        "missing session_document group for the generic TLC controls"
    );
    Ok(groups)
}

pub(super) fn select_group(
    root: &Path,
    registry: &CanonicalRegistry,
    name: &str,
) -> Result<Vec<String>> {
    let canonical = registry
        .machines
        .iter()
        .map(|machine| machine_slug(&machine.machine))
        .collect();
    let groups = validate_groups(&read_workflow(root)?, &canonical)?;
    let Some(group) = groups.into_iter().find(|group| group.group == name) else {
        bail!("unknown exclusivity group {name:?}");
    };
    println!(
        "exclusivity group {}: {} companion(s), nightly limit {} minutes; complete partition verified",
        group.group,
        group.machines.len(),
        group.timeout_minutes
    );
    Ok(group.machines)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::panic)]
    use super::*;
    use clap::Parser;
    use serde_json::json;

    fn fixture() -> Value {
        json!({"jobs": {"machine-verify-exclusivity": {
            "timeout-minutes": "${{ matrix.timeout_minutes }}",
            "env": {"MACHINE_EXCLUSIVITY_GROUP": "${{ matrix.group }}"},
            "strategy": {"fail-fast": false, "max-parallel": 2, "matrix": {"include": [
                {"group": "session_document", "timeout_minutes": 80, "machines": ["session_document"]},
                {"group": "remaining", "timeout_minutes": 135, "machines": ["auth"]}
            ]}}
        }}})
    }

    fn canonical() -> BTreeSet<String> {
        ["session_document".into(), "auth".into()].into()
    }

    #[test]
    fn exclusivity_groups_cover_the_actual_canonical_registry_once() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let registry = CanonicalRegistry::load();
        let canonical = registry
            .machines
            .iter()
            .map(|m| machine_slug(&m.machine))
            .collect();
        let groups = validate_groups(&read_workflow(&root).expect("workflow"), &canonical)
            .expect("partition");
        assert_eq!(groups.len(), 5);
        assert_eq!(
            groups
                .iter()
                .map(|group| group.machines.len())
                .sum::<usize>(),
            canonical.len()
        );
        for group in groups {
            assert_eq!(
                select_group(&root, &registry, &group.group).expect("selection"),
                group.machines
            );
        }
        assert!(select_group(&root, &registry, "not_a_group").is_err());
    }

    #[test]
    fn exclusivity_groups_reject_missing_duplicate_and_unknown_companions() {
        assert!(validate_groups(&fixture(), &canonical()).is_ok());
        for (replacement, expected) in [
            (json!([]), "empty exclusivity group"),
            (
                json!(["session_document"]),
                "duplicate exclusivity companion",
            ),
            (json!(["unknown"]), "unknown exclusivity companion"),
        ] {
            let mut workflow = fixture();
            workflow["jobs"]["machine-verify-exclusivity"]["strategy"]["matrix"]["include"][1]["machines"] =
                replacement;
            assert!(
                validate_groups(&workflow, &canonical())
                    .expect_err("must refuse")
                    .to_string()
                    .contains(expected)
            );
        }
        let mut workflow = fixture();
        workflow["jobs"]["machine-verify-exclusivity"]["strategy"]["matrix"]["include"]
            .as_array_mut()
            .expect("rows")
            .pop();
        assert!(
            validate_groups(&workflow, &canonical())
                .expect_err("omitted matrix row")
                .to_string()
                .contains("missing exclusivity companions")
        );
    }

    #[test]
    fn exclusivity_groups_reject_duplicate_groups_and_matrix_expansion() {
        let mut workflow = fixture();
        workflow["jobs"]["machine-verify-exclusivity"]["strategy"]["matrix"]["include"][1]["group"] =
            json!("session_document");
        assert!(
            validate_groups(&workflow, &canonical())
                .expect_err("duplicate id")
                .to_string()
                .contains("duplicate exclusivity group")
        );
        let mut workflow = fixture();
        workflow["jobs"]["machine-verify-exclusivity"]["strategy"]["matrix"]["another_axis"] =
            json!([1, 2]);
        assert!(validate_groups(&workflow, &canonical()).is_err());
        let mut workflow = fixture();
        workflow["jobs"]["machine-verify-exclusivity"]["env"]["MACHINE_EXCLUSIVITY_GROUP"] =
            json!("remaining");
        assert!(validate_groups(&workflow, &canonical()).is_err());
    }

    #[test]
    fn exclusivity_group_cli_cannot_broaden_the_requested_selection() {
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            verify: super::super::VerifyArgs,
        }
        for extra in [
            vec!["--all"],
            vec!["--machine", "auth"],
            vec!["--composition", "auth_lease_bundle"],
        ] {
            let mut args = vec!["xtask", "--exclusivity", "--exclusivity-group", "mob"];
            args.extend(extra);
            assert!(Cli::try_parse_from(args).is_err());
        }
        assert!(Cli::try_parse_from(["xtask", "--exclusivity-group", "mob"]).is_err());
        assert!(
            Cli::try_parse_from(["xtask", "--exclusivity", "--exclusivity-group", "mob"]).is_ok()
        );
    }
}
